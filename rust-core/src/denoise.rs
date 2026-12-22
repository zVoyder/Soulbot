//! Bounded, local DeepFilterNet3 DSP transport. Call only from an off-audio
//! thread, with one instance per authorized microphone/speaker stream.
//! No audio files, network traffic, shell or user-controlled command lines.
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender, TrySendError},
};
use std::time::{Duration, Instant};

pub const FRAME_SIZE: usize = 480;
pub const SAMPLE_RATE: u32 = 48_000;
pub const ALGORITHMIC_DELAY_SAMPLES: usize = 1440;
pub const MAX_BATCH: usize = 4;
pub const MODEL_NAME: &str = "DeepFilterNet3_onnx.tar.gz";
pub const MODEL_SHA256: &str = "c94d91f70911001c946e0fabb4aa9adc37045f45a03b56008cb0c8244cb63616";
const MODEL_SIZE: u64 = 7_983_136;
#[cfg(windows)]
pub const WORKER_NAME: &str = "soulbot-dfn3-worker.exe";
#[cfg(not(windows))]
pub const WORKER_NAME: &str = "soulbot-dfn3-worker";
const READY: &[u8; 8] = b"SDFN\x01\0\0\0";
const IO_DEADLINE: Duration = Duration::from_millis(30);
const ADMIN_DEADLINE: Duration = Duration::from_secs(3);

pub type Frame = [f32; FRAME_SIZE];

#[derive(Debug)]
pub enum DenoiseError {
    Integrity,
    Io(io::Error),
    Protocol,
    InvalidFrame,
    Overloaded,
    Timeout,
    Cancelled,
    Closed,
}
impl std::fmt::Display for DenoiseError {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(_) => write!(out, "Local denoiser I/O failed"),
            other => write!(out, "Local denoiser: {other:?}"),
        }
    }
}
impl std::error::Error for DenoiseError {}
impl From<io::Error> for DenoiseError {
    fn from(err: io::Error) -> Self { Self::Io(err) }
}

fn verify(dir: &Path, name: &str, hash: &str, min: u64, max: u64) -> Result<PathBuf, DenoiseError> {
    let path = dir.join(name);
    let meta = path.symlink_metadata()?;
    if !meta.file_type().is_file() || meta.len() < min || meta.len() > max ||
        path.canonicalize()?.parent() != Some(dir) {
        return Err(DenoiseError::Integrity);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reject reparse points (including non-symlink reparse files).
        if meta.file_attributes() & 0x400 != 0 { return Err(DenoiseError::Integrity); }
    }
    let mut file = std::fs::File::open(&path)?;
    let mut sha = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut len = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 { break; }
        len += n as u64;
        if len > max { return Err(DenoiseError::Integrity); }
        sha.update(&buf[..n]);
    }
    if len != meta.len() || format!("{:x}", sha.finalize()) != hash {
        return Err(DenoiseError::Integrity);
    }
    Ok(path)
}

type Reply = Result<Vec<Frame>, DenoiseError>;
struct Request {
    command: [u8; 2],
    frames: Vec<Frame>,
    reply: SyncSender<Reply>,
}

fn read_ready(reader: &mut impl Read) -> Result<(), DenoiseError> {
    let mut ready = [0u8; 8];
    reader.read_exact(&mut ready)?;
    if &ready != READY { return Err(DenoiseError::Protocol); }
    Ok(())
}

fn exchange(input: &mut impl Write, output: &mut impl Read, request: &Request) -> Reply {
    input.write_all(&request.command)?;
    let mut bytes = [0u8; MAX_BATCH * FRAME_SIZE * 4];
    let size = request.frames.len() * FRAME_SIZE * 4;
    for (sample, wire) in request.frames.iter().flatten().zip(bytes[..size].chunks_exact_mut(4)) {
        wire.copy_from_slice(&sample.to_le_bytes());
    }
    input.write_all(&bytes[..size])?;
    input.flush()?;
    let mut response = [0u8; 2];
    output.read_exact(&mut response)?;
    if response != request.command { return Err(DenoiseError::Protocol); }
    output.read_exact(&mut bytes[..size])?;
    let mut frames = vec![[0.; FRAME_SIZE]; request.frames.len()];
    for (sample, wire) in frames.iter_mut().flatten().zip(bytes[..size].chunks_exact(4)) {
        *sample = f32::from_le_bytes(wire.try_into().map_err(|_| DenoiseError::Protocol)?);
        if !sample.is_finite() || sample.abs() > 1.0 {
            return Err(DenoiseError::Protocol);
        }
    }
    Ok(frames)
}

fn await_reply<T>(receiver: &Receiver<T>, deadline: Duration, cancel: &AtomicBool) -> Result<T, DenoiseError> {
    let start = Instant::now();
    loop {
        if cancel.load(Ordering::Acquire) { return Err(DenoiseError::Cancelled); }
        let remaining = deadline.saturating_sub(start.elapsed());
        if remaining.is_zero() { return Err(DenoiseError::Timeout); }
        match receiver.recv_timeout(remaining.min(Duration::from_millis(2))) {
            Ok(value) => {
                if cancel.load(Ordering::Acquire) { return Err(DenoiseError::Cancelled); }
                return Ok(value);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(DenoiseError::Closed),
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
    }
}

/// A persistent *single-stream* filter. The caller must not share this across
/// sources. A failed operation invalidates the process; start a new one only
/// after discarding the old delayed timeline and resetting downstream VAD.
pub struct DeepFilter {
    child: Option<Child>,
    requests: Option<SyncSender<Request>>,
}

impl DeepFilter {
    /// engine_dir must be an app-managed, write-protected install directory.
    /// trusted_exe_sha256 is a platform-specific digest from the trusted
    /// package manifest (never provider/user input). Model hash is fixed.
    /// Never run this on a real-time audio callback: verifies disk bytes and
    /// loads the local model. No user audio is involved in startup.
    pub fn start(engine_dir: &Path, trusted_exe_sha256: &str) -> Result<Self, DenoiseError> {
        let dir = engine_dir.canonicalize()?;
        let binary = verify(&dir, WORKER_NAME, trusted_exe_sha256, 1, 128 * 1024 * 1024)?;
        let model = verify(&dir, MODEL_NAME, MODEL_SHA256, MODEL_SIZE, MODEL_SIZE)?;
        let mut command = Command::new(binary);
        command.arg(model).current_dir(dir)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        // Remove provider credentials and arbitrary inherited environment.
        command.env_clear();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            if let Some(root) = std::env::var_os("SystemRoot") { command.env("SystemRoot", root); }
        }
        let mut instance = Self { child: Some(crate::owned_worker::spawn(&mut command)?), requests: None };
        let child = instance.child.as_mut().ok_or(DenoiseError::Closed)?;
        let mut input = child.stdin.take().ok_or(DenoiseError::Closed)?;
        let mut output = child.stdout.take().ok_or(DenoiseError::Closed)?;
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (requests, requests_rx) = mpsc::sync_channel::<Request>(1);
        std::thread::Builder::new().name("soulbot-denoise-io".into()).spawn(move || {
            let ready = read_ready(&mut output);
            let ok = ready.is_ok();
            if ready_tx.send(ready).is_err() || !ok { return; }
            for request in requests_rx {
                let response = exchange(&mut input, &mut output, &request);
                let ok = response.is_ok();
                if request.reply.send(response).is_err() || !ok { return; }
            }
        })?;
        let cancel = AtomicBool::new(false);
        await_reply(&ready_rx, ADMIN_DEADLINE, &cancel)??;
        instance.requests = Some(requests);
        Ok(instance)
    }

    fn call(&mut self, command: [u8; 2], frames: Vec<Frame>, deadline: Duration, cancel: &AtomicBool) -> Reply {
        let result = (|| {
            if cancel.load(Ordering::Acquire) { return Err(DenoiseError::Cancelled); }
            let (send, receive) = mpsc::sync_channel(1);
            let request = Request { command, frames, reply: send };
            self.requests.as_ref().ok_or(DenoiseError::Closed)?
                .try_send(request).map_err(|e| match e {
                    TrySendError::Full(_) => DenoiseError::Overloaded,
                    TrySendError::Disconnected(_) => DenoiseError::Closed,
                })?;
            await_reply(&receive, deadline, cancel)?
        })();
        if result.is_err() { self.stop(); }
        result
    }

    /// Process one to four consecutive frames; prefer 1 for low latency or 2
    /// for each decoded 20ms Discord packet. Never queue while waiting. A
    /// cancellation/timeout closes this exact process and invalidates state.
    pub fn process(&mut self, frames: &[Frame], cancel: &AtomicBool) -> Reply {
        if frames.is_empty() || frames.len() > MAX_BATCH || frames.iter().flatten().any(|s| !s.is_finite()) {
            self.stop();
            return Err(DenoiseError::InvalidFrame);
        }
        self.call([1, frames.len() as u8], frames.to_vec(), IO_DEADLINE, cancel)
    }

    /// Force clean state between routes/sources (all old filter delay and
    /// downstream VAD context must separately be discarded by the caller).
    pub fn reset(&mut self, cancel: &AtomicBool) -> Result<(), DenoiseError> {
        self.call([2, 0], Vec::new(), ADMIN_DEADLINE, cancel).map(|_| ())
    }

    /// Drop pipes and terminate only the child spawned by this instance.
    /// Child reap runs off the caller's path; OS closes pipes, unblocking I/O.
    pub fn stop(&mut self) {
        self.requests.take();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            // The owned handle is moved to the reaper; no PID lookup.
            let _ = std::thread::Builder::new().name("soulbot-denoise-reap".into()).spawn(move || {
                let _ = child.wait();
            });
        }
    }
}
impl Drop for DeepFilter { fn drop(&mut self) { self.stop(); } }

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    #[test]
    fn wire_roundtrip_and_protocol_validation() {
        let samples = vec![[0.25; FRAME_SIZE], [-0.5; FRAME_SIZE]];
        let (reply, _) = mpsc::sync_channel(1);
        let request = Request { command: [1, 2], frames: samples.clone(), reply };
        let mut response = vec![1, 2];
        for s in samples.iter().flatten() { response.extend_from_slice(&s.to_le_bytes()); }
        let mut sent = vec![];
        assert_eq!(exchange(&mut sent, &mut Cursor::new(&response), &request).unwrap(), samples);
        assert_eq!(sent, response);
        response[0] = 2;
        assert!(matches!(exchange(&mut vec![], &mut Cursor::new(&response), &request), Err(DenoiseError::Protocol)));
        response[0] = 1;
        response[2..6].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(matches!(exchange(&mut vec![], &mut Cursor::new(&response), &request), Err(DenoiseError::Protocol)));
    }
    #[test]
    fn ready_requires_exact_protocol() {
        assert!(read_ready(&mut Cursor::new(READY)).is_ok());
        assert!(matches!(read_ready(&mut Cursor::new(b"SDFN\x02\0\0\0")), Err(DenoiseError::Protocol)));
    }
    #[test]
    fn invalid_frame_discards_worker_state() {
        let mut filter = DeepFilter { child: None, requests: None };
        assert!(matches!(filter.process(&[], &AtomicBool::new(false)), Err(DenoiseError::InvalidFrame)));
        assert!(matches!(filter.process(&[[f32::NAN; FRAME_SIZE]], &AtomicBool::new(false)), Err(DenoiseError::InvalidFrame)));
    }
    #[test]
    fn blocked_worker_request_invalidates_transport() {
        let (send, receiver) = mpsc::sync_channel::<Request>(1);
        let mut filter = DeepFilter { child: None, requests: Some(send) };
        let start = Instant::now();
        // Receiver intentionally never responds to a valid in-flight request.
        assert!(matches!(filter.process(&[[0.; FRAME_SIZE]], &AtomicBool::new(false)), Err(DenoiseError::Timeout)));
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(filter.requests.is_none());
        let stale = receiver.try_recv().unwrap();
        assert!(stale.reply.send(Ok(vec![[0.; FRAME_SIZE]])).is_err());
    }
    /// Explicit local QA only: fixture directory must contain a trusted
    /// freshly built executable plus the pinned official model.
    #[test]
    #[ignore = "requires a locally built and trusted DFN3 worker fixture"]
    fn real_model_process_reset_and_cancel() {
        let path = std::env::var_os("SOULBOT_DFN3_TEST_DIR").expect("test fixture directory");
        let dir = Path::new(&path);
        // QA supplies an independently verified digest from Get-FileHash.
        let digest = std::env::var("SOULBOT_DFN3_TEST_SHA256").expect("test fixture executable hash");
        assert!(DeepFilter::start(dir, "bad").is_err());
        let mut filter = DeepFilter::start(dir, &digest).unwrap();
        let cancel = AtomicBool::new(false);
        assert_eq!(filter.process(&[[0.; FRAME_SIZE]; 2], &cancel).unwrap(), vec![[0.; FRAME_SIZE]; 2]);
        for _ in 0..5 { filter.process(&[[0.25; FRAME_SIZE]; 2], &cancel).unwrap(); }
        filter.reset(&cancel).unwrap();
        assert_eq!(filter.process(&[[0.; FRAME_SIZE]; 2], &cancel).unwrap(), vec![[0.; FRAME_SIZE]; 2]);
        assert!(matches!(filter.process(&[[0.; FRAME_SIZE]], &AtomicBool::new(true)), Err(DenoiseError::Cancelled)));
        assert!(filter.process(&[[0.; FRAME_SIZE]], &cancel).is_err());
    }
    #[test]
    fn cancellation_and_timeouts_are_bounded() {
        let (_tx, rx) = mpsc::sync_channel::<()>(1);
        assert!(matches!(await_reply(&rx, Duration::from_millis(5), &AtomicBool::new(false)), Err(DenoiseError::Timeout)));
        assert!(matches!(await_reply(&rx, Duration::from_secs(2), &AtomicBool::new(true)), Err(DenoiseError::Cancelled)));
    }
}
