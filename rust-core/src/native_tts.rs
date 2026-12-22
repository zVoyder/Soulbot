// Local Qwen TTS protocol adapter. Launch configuration must come exclusively from
// digest-verified native engine/model packages, never renderer-provided paths.
use std::{
    fs, io::{Read, Write}, path::{Component, Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{atomic::{AtomicBool, Ordering}, mpsc, Mutex, MutexGuard, TryLockError},
    thread::{self, JoinHandle}, time::{Duration, Instant},
};

const READY: u8 = 1;
const PCM: u8 = 2;
const DONE: u8 = 3;
const ERROR: u8 = 4;
const FORMAT: &[u8] = b"{\"protocol\":1,\"encoding\":\"pcm16le\",\"rate\":24000,\"channels\":1}";
const MAX_FRAME: usize = 48_000;
const MAX_PCM: usize = 24_000 * 12 * 2;
const RATE: u32 = 24_000;
const TICK: Duration = Duration::from_millis(25);
const WARM_TIMEOUT: Duration = Duration::from_secs(90);
const SPEECH_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NativeDevice { Cpu, Vulkan, Cuda }
impl NativeDevice {
    fn as_arg(self) -> &'static str {
        match self { Self::Cpu => "CPU", Self::Vulkan => "Vulkan0", Self::Cuda => "CUDA0" }
    }
}
#[derive(Clone, Debug)]
pub struct NativeTtsConfig {
    pub executable: PathBuf,
    pub talker: PathBuf,
    pub codec: PathBuf,
    pub cache: PathBuf,
    pub device: NativeDevice,
}

fn checked_path(path: &Path, directory: bool) -> Result<PathBuf, String> {
    let fail = || "Native speech package path is not a verified local file or directory.".to_owned();
    if !path.is_absolute() { return Err(fail()); }
    // Reject traversal and Windows alternate data stream/device/remote roots.
    for component in path.components() {
        match component {
            Component::ParentDir | Component::CurDir => return Err(fail()),
            #[cfg(windows)]
            Component::Prefix(prefix) => {
                use std::path::Prefix;
                if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
                    return Err(fail());
                }
            }
            #[cfg(windows)]
            Component::Normal(part) if part.to_string_lossy().contains(':') => return Err(fail()),
            _ => {},
        }
    }
    for ancestor in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        let meta = fs::symlink_metadata(ancestor).map_err(|_| fail())?;
        if meta.file_type().is_symlink() { return Err(fail()); }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 { return Err(fail()); }
        }
    }
    let meta = fs::metadata(path).map_err(|_| fail())?;
    if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
        return Err(fail());
    }
    Ok(path.to_path_buf())
}
impl NativeTtsConfig {
    fn verified(&self) -> Result<Self, String> {
        Ok(Self {
            executable: checked_path(&self.executable, false)?,
            talker: checked_path(&self.talker, false)?,
            codec: checked_path(&self.codec, false)?,
            cache: checked_path(&self.cache, true)?,
            device: self.device,
        })
    }
}
fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) { Err("Native speech cancelled.".into()) } else { Ok(()) }
}
#[derive(Debug)]
struct Frame { tag: u8, id: u64, payload: Vec<u8> }
fn frame(reader: &mut impl Read) -> Result<Frame, String> {
    let corrupt = || "Native speech protocol returned an invalid frame.".to_owned();
    let mut size = [0; 4];
    reader.read_exact(&mut size).map_err(|_| "Native speech sidecar closed its output.".to_owned())?;
    let size = u32::from_le_bytes(size) as usize;
    if !(9..=MAX_FRAME + 9).contains(&size) { return Err(corrupt()); }
    let mut head = [0; 9];
    reader.read_exact(&mut head).map_err(|_| corrupt())?;
    let tag = head[0];
    let id = u64::from_le_bytes(head[1..9].try_into().map_err(|_| corrupt())?);
    let len = size - 9;
    match tag {
        READY if id == 0 && len == FORMAT.len() => {},
        PCM if id > 0 && len > 0 && len % 2 == 0 => {},
        DONE if id > 0 && len == 0 => {},
        ERROR if len > 0 && len <= 128 => {},
        _ => return Err(corrupt()),
    }
    let mut payload = vec![0; len];
    reader.read_exact(&mut payload).map_err(|_| corrupt())?;
    Ok(Frame { tag, id, payload })
}

fn wav(pcm: &[u8]) -> Result<Vec<u8>, String> {
    if pcm.is_empty() || pcm.len() > MAX_PCM || pcm.len() % 2 != 0 {
        return Err("Invalid native speech PCM.".into());
    }
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    out.extend_from_slice(pcm);
    let format = crate::validate_wave(&out).map_err(|_| "Native speech WAV validation failed.")?;
    if format.channels != 1 || format.sample_rate != RATE || format.frames * 2 != pcm.len() {
        return Err("Native speech WAV format mismatch.".into());
    }
    Ok(out)
}

struct Process {
    child: Child,
    input: ChildStdin,
    receiver: Option<mpsc::Receiver<Result<Frame, String>>>,
    reader: Option<JoinHandle<()>>,
    request_id: u64,
}
impl Drop for Process {
    fn drop(&mut self) {
        // Disconnect the bounded queue before waiting: a producer blocked at
        // capacity must wake even if we've stopped consuming after cancellation.
        self.receiver.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            // A child we launched must close stdout on exit. Do not block the
            // caller if an erroneous native child has inherited pipe handles.
            if reader.is_finished() { let _ = reader.join(); }
        }
    }
}
impl Process {
    fn launch(config: &NativeTtsConfig, cancel: &AtomicBool) -> Result<Self, String> {
        check_cancel(cancel)?;
        let config = config.verified()?;
        let engine_dir = config.executable.parent().ok_or("Invalid native engine directory.")?;
        let mut command = Command::new(&config.executable);
        command.arg("custom").arg(&config.talker).arg(&config.codec).arg(config.device.as_arg())
            .current_dir(&config.cache).stdin(Stdio::piped()).stdout(Stdio::piped())
            .stderr(Stdio::null()).env_clear()
            .env("HOME", &config.cache).env("TMP", &config.cache)
            .env("TEMP", &config.cache).env("TMPDIR", &config.cache)
            .env("HF_HUB_OFFLINE", "1").env("TRANSFORMERS_OFFLINE", "1");
        // Linux loader may need the colocated, manifest-verified native libs.
        // Windows searches the executable directory itself; do not inherit PATH.
        #[cfg(target_os = "linux")]
        command.env("LD_LIBRARY_PATH", engine_dir);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let _ = engine_dir;
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW
            if let Some(root) = std::env::var_os("SystemRoot") {
                let root = checked_path(Path::new(&root), true)?;
                command.env("SystemRoot", root);
            }
        }
        let _ = engine_dir;
        let mut child = command.spawn().map_err(|_| "Could not launch local native speech sidecar.")?;
        let Some(input) = child.stdin.take() else {
            let _ = child.kill(); let _ = child.wait();
            return Err("Native speech subprocess stdin unavailable.".into());
        };
        let Some(mut output) = child.stdout.take() else {
            let _ = child.kill(); let _ = child.wait();
            return Err("Native speech subprocess stdout unavailable.".into());
        };
        let (send, receiver) = mpsc::sync_channel(8);
        let reader = match thread::Builder::new().name("native-tts-reader".into()).spawn(move || {
            loop {
                let result = frame(&mut output);
                let stop = result.is_err();
                if send.send(result).is_err() || stop { break; }
            }
        }) {
            Ok(reader) => reader,
            Err(_) => { let _ = child.kill(); let _ = child.wait(); return Err("Could not start native speech reader.".into()); }
        };
        let process = Self { child, input, receiver: Some(receiver), reader: Some(reader), request_id: 0 };
        let ready = process.receive(Instant::now() + WARM_TIMEOUT, cancel)?;
        if ready.tag != READY || ready.id != 0 || ready.payload != FORMAT {
            return Err("Native speech sidecar did not negotiate PCM16LE at 24 kHz mono.".into());
        }
        Ok(process)
    }
    fn receive(&self, deadline: Instant, cancel: &AtomicBool) -> Result<Frame, String> {
        let receiver = self.receiver.as_ref().ok_or("Native speech reader is unavailable.")?;
        loop {
            check_cancel(cancel)?;
            if Instant::now() >= deadline { return Err("Native speech timed out.".into()); }
            match receiver.recv_timeout(TICK) {
                Ok(result) => { check_cancel(cancel)?; return result; }
                Err(mpsc::RecvTimeoutError::Timeout) => {},
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("Native speech reader disconnected.".into()),
            }
        }
    }
    fn speak(&mut self, text: &str, language: &str, speaker: &str, cancel: &AtomicBool,
        emit: &mut impl FnMut(Vec<u8>) -> Result<(), String>) -> Result<(), String> {
        check_cancel(cancel)?;
        self.request_id = self.request_id.checked_add(1).filter(|id| *id <= 9_007_199_254_740_991)
            .ok_or("Native speech request IDs exhausted.")?;
        let id = self.request_id;
        let request = serde_json::to_vec(&serde_json::json!({
            "id": id, "op": "speak", "text": text, "language": language, "speaker": speaker,
        })).map_err(|_| "Could not encode native speech request.")?;
        // Requests never contain paths or reference audio; caller text is
        // bounded and controls rejected, so a request fits in one pipe buffer.
        if request.is_empty() || request.len() > 4096 { return Err("Native speech request is too large.".into()); }
        self.input.write_all(&(request.len() as u32).to_le_bytes())
            .and_then(|_| self.input.write_all(&request)).and_then(|_| self.input.flush())
            .map_err(|_| "Could not send native speech request.")?;
        let deadline = Instant::now() + SPEECH_TIMEOUT;
        let mut total = 0usize;
        loop {
            let received = self.receive(deadline, cancel)?;
            if received.id != id { return Err("Native speech request ID mismatch.".into()); }
            match received.tag {
                PCM => {
                    total += received.payload.len();
                    if total > MAX_PCM { return Err("Native speech output exceeded its duration limit.".into()); }
                    check_cancel(cancel)?;
                    emit(wav(&received.payload)?)?;
                    check_cancel(cancel)?;
                }
                DONE if total > 0 => return Ok(()),
                ERROR => return Err("Native speech synthesis failed.".into()),
                _ => return Err("Native speech protocol returned an unexpected response.".into()),
            }
        }
    }
}

pub struct NativeTtsWorker {
    config: NativeTtsConfig,
    process: Mutex<Option<Process>>,
}
impl NativeTtsWorker {
    pub fn new(config: NativeTtsConfig) -> Result<Self, String> {
        Ok(Self { config: config.verified()?, process: Mutex::new(None) })
    }
    fn locked(&self, cancel: &AtomicBool) -> Result<MutexGuard<'_, Option<Process>>, String> {
        let deadline = Instant::now() + SPEECH_TIMEOUT;
        loop {
            check_cancel(cancel)?;
            match self.process.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(TryLockError::Poisoned(_)) => return Err("Native speech worker lock is unavailable.".into()),
                Err(TryLockError::WouldBlock) => {
                    if Instant::now() >= deadline { return Err("Native speech worker is busy.".into()); }
                    thread::sleep(TICK);
                }
            }
        }
    }
    fn ensure(&self, process: &mut Option<Process>, cancel: &AtomicBool) -> Result<(), String> {
        check_cancel(cancel)?;
        if let Some(running) = process {
            match running.child.try_wait() {
                Ok(None) => return Ok(()),
                _ => { process.take(); },
            }
        }
        *process = Some(Process::launch(&self.config, cancel)?);
        Ok(())
    }
    pub fn warm(&self, cancel: &AtomicBool) -> Result<(), String> {
        let mut guard = self.locked(cancel)?;
        let result = self.ensure(&mut guard, cancel).and_then(|_| check_cancel(cancel));
        if result.is_err() { guard.take(); }
        result
    }
    pub fn synthesize_stream(&self, text: &str, language: &str, speaker: &str,
        cancel: &AtomicBool, mut emit: impl FnMut(Vec<u8>) -> Result<(), String>) -> Result<(), String> {
        check_cancel(cancel)?;
        let text = text.trim();
        let speaker = speaker.to_ascii_lowercase();
        let language = if language.trim().is_empty() { "auto" } else { language };
        let valid = |s: &str, max: usize| !s.trim().is_empty() && s.len() <= max
            && !s.chars().any(char::is_control);
        if !valid(text, 800) || !valid(&speaker, 24)
            || !matches!(language, "auto" | "chinese" | "english" | "japanese" | "korean" | "german" | "french" | "russian" | "portuguese" | "spanish" | "italian") {
            return Err("Invalid native speech text, language or speaker.".into());
        }
        let mut guard = self.locked(cancel)?;
        self.ensure(&mut guard, cancel)?;
        let result = guard.as_mut().ok_or("Native speech sidecar unavailable.")?
            .speak(text, language, &speaker, cancel, &mut emit);
        // A failed, interrupted or malformed generation cannot leak its
        // queued frames into the next utterance; recycle the child.
        if result.is_err() { guard.take(); }
        result
    }
    pub fn synthesize(&self, text: &str, language: &str, speaker: &str, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
        let mut combined = Vec::new();
        self.synthesize_stream(text, language, speaker, cancel, |chunk| {
            combined.extend_from_slice(&chunk[44..]);
            Ok(())
        })?;
        check_cancel(cancel)?;
        wav(&combined)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounds_and_negotiates_frames() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(9 + FORMAT.len() as u32).to_le_bytes());
        bytes.push(READY); bytes.extend(0_u64.to_le_bytes()); bytes.extend(FORMAT);
        let decoded = frame(&mut bytes.as_slice()).unwrap();
        assert_eq!(decoded.payload, FORMAT);
        assert!(frame(&mut u32::MAX.to_le_bytes().as_slice()).is_err());
        let invalid = [10,0,0,0,PCM,1,0,0,0,0,0,0,0,1];
        assert!(frame(&mut invalid.as_slice()).is_err()); // odd length
    }
    #[test]
    fn makes_valid_mono_pcm16_wav() {
        let bytes=wav(&[0,0,255,127,0,128]).unwrap();
        let info=crate::validate_wave(&bytes).unwrap();
        assert_eq!(info.channels,1); assert_eq!(info.sample_rate,24000); assert_eq!(info.frames,3);
        assert_eq!(&bytes[44..], &[0,0,255,127,0,128]);
        assert!(wav(&[1]).is_err());
    }
}

#[cfg(all(test, unix))]
mod process_tests {
    use super::*;
    use std::{os::unix::fs::{PermissionsExt, DirBuilderExt}, sync::atomic::AtomicU64};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }
    impl Fixture {
        fn worker() -> (Self, NativeTtsWorker) {
            let dir = std::env::temp_dir().join(format!("soulbot-native-tts-{}-{}",
                std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
            fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
            let dir = fs::canonicalize(dir).unwrap();
            let executable = dir.join("fake-sidecar");
            fs::write(&executable, r#"#!/usr/bin/python3
import json, os, struct, sys, time
assert len(sys.argv)==5 and sys.argv[1]=='custom' and sys.argv[4]=='CPU'
assert 'DISCORD_TOKEN' not in os.environ
assert os.environ.get('HF_HUB_OFFLINE')=='1'
assert os.environ.get('HOME')==os.getcwd()
def emit(tag,id,payload=b''):
    sys.stdout.buffer.write(struct.pack('<IBQ',9+len(payload),tag,id)+payload)
    sys.stdout.buffer.flush()
emit(1,0,b'{"protocol":1,"encoding":"pcm16le","rate":24000,"channels":1}')
while True:
    header=sys.stdin.buffer.read(4)
    if not header: break
    length,=struct.unpack('<I',header)
    req=json.loads(sys.stdin.buffer.read(length))
    assert req['op']=='speak' and req['speaker']=='ryan'
    id=req['id']
    if req['text']=='bad':
        emit(2,id+1,b'\x01\x00')
        continue
    emit(2,id,struct.pack('<H',id))
    if req['text']=='wait':
        time.sleep(30)
    emit(2,id,b'\x00\x00')
    emit(3,id)
"#).unwrap();
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
            let talker=dir.join("model"); fs::write(&talker,b"fixture").unwrap();
            let codec=dir.join("tokenizer"); fs::write(&codec,b"fixture").unwrap();
            let worker=NativeTtsWorker::new(NativeTtsConfig{
                executable,talker,codec,cache:dir.clone(),device:NativeDevice::Cpu
            }).unwrap();
            (Self(dir),worker)
        }
    }
    #[test]
    fn real_stdio_fixture_reuses_child_discards_stale_ids_and_restarts_on_cancel() {
        let (_fixture, worker)=Fixture::worker();
        let cancel=AtomicBool::new(false);
        worker.warm(&cancel).unwrap();
        for id in [1u8, 2] {
            let result=worker.synthesize("hello","english","ryan",&cancel).unwrap();
            assert_eq!(&result[44..], &[id,0,0,0]);
        }
        let start=Instant::now();
        let mut chunks=0;
        assert!(worker.synthesize_stream("wait","english","ryan",&cancel,|part| {
            assert_eq!(&part[44..], &[3,0]); chunks+=1;
            cancel.store(true,Ordering::Release); Ok(())
        }).is_err());
        assert_eq!(chunks,1);
        assert!(start.elapsed()<Duration::from_secs(3));
        cancel.store(false,Ordering::Release);
        let result=worker.synthesize("hello","english","ryan",&cancel).unwrap();
        assert_eq!(&result[44..], &[1,0,0,0]); // request ID restarted on new child
        assert!(worker.synthesize("bad","english","ryan",&cancel).is_err());
        let result=worker.synthesize("hello","english","ryan",&cancel).unwrap();
        assert_eq!(&result[44..], &[1,0,0,0]); // mismatched response also recycled child
    }
    #[test]
    fn rejects_linked_package_paths() {
        let (fixture, _worker)=Fixture::worker();
        let link=fixture.0.join("linked");
        std::os::unix::fs::symlink(fixture.0.join("model"),&link).unwrap();
        assert!(checked_path(&link,false).is_err());
    }
}
