//! Optional local speech engines. Call the blocking public methods on a worker thread.
use std::env;
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const MAX_WAV: usize = 32 * 1024 * 1024;
const MAX_TRANSCRIPT: usize = 256 * 1024;
const MAX_TTS_TEXT: usize = 8000;
const WHISPER_TIMEOUT: Duration = Duration::from_secs(120);
const PIPER_TIMEOUT: Duration = Duration::from_secs(75);
const POLL_INTERVAL: Duration = Duration::from_millis(12);
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub enum EngineError {
    InvalidInput(&'static str),
    Configuration(&'static str),
    Io { stage: &'static str, source: io::Error },
    Exit { engine: &'static str, code: Option<i32> },
    Cancelled,
    TimedOut(&'static str),
    Protocol(&'static str),
    // Safe internal PCM guard diagnostics: never model/server text or audio.
    VoiceOutput(String),
    HttpStatus(u16),
}
impl fmt::Display for EngineError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(message) | Self::Configuration(message) => out.write_str(message),
            Self::Io { stage, source } => write!(out, "{stage}: {source}"),
            Self::Exit { engine, code: Some(code) } => write!(out, "{engine} exited with code {code}."),
            Self::Exit { engine, code: None } => write!(out, "{engine} stopped unexpectedly."),
            Self::Cancelled => out.write_str("Local voice operation cancelled."),
            Self::TimedOut(engine) => write!(out, "{engine} did not finish in time."),
            Self::Protocol(message) => out.write_str(message),
            Self::VoiceOutput(message) => out.write_str(message),
            Self::HttpStatus(code) => write!(out, "Local llama-server returned HTTP {code}."),
        }
    }
}
impl Error for EngineError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        if let Self::Io { source, .. } = self { Some(source) } else { None }
    }
}

fn io_at(stage: &'static str, source: io::Error) -> EngineError {
    EngineError::Io { stage, source }
}
fn check_cancel(cancel: &AtomicBool) -> Result<(), EngineError> {
    if cancel.load(Ordering::Acquire) { Err(EngineError::Cancelled) } else { Ok(()) }
}
fn local_absolute(path: &Path) -> bool {
    if !path.is_absolute() { return false; }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        matches!(path.components().next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    }
    #[cfg(not(windows))]
    { true }
}
fn local_file(path: &Path, invalid: &'static str) -> Result<PathBuf, EngineError> {
    if !local_absolute(path) { return Err(EngineError::Configuration(invalid)); }
    let canonical = path.canonicalize().map_err(|_| EngineError::Configuration(invalid))?;
    if !local_absolute(&canonical) || !canonical.is_file() {
        return Err(EngineError::Configuration(invalid));
    }
    Ok(canonical)
}
fn verify_wav(bytes: &[u8]) -> Result<(), EngineError> {
    if bytes.len() < 44 || bytes.len() > MAX_WAV ||
        bytes.get(0..4) != Some(&b"RIFF"[..]) || bytes.get(8..12) != Some(&b"WAVE"[..]) ||
        u32::from_le_bytes(bytes[4..8].try_into().expect("validated WAV header length")) as usize != bytes.len() - 8
    {
        return Err(EngineError::InvalidInput("Expected a complete RIFF/WAVE file of at most 32 MiB."));
    }
    Ok(())
}

// Upstream native Piper writes IEEE float32 while the Python and older CLIs
// write PCM16. Keep that distinction at the engine boundary: all callers
// receive canonical mono PCM16, and the recording input contract is unchanged.
fn normalize_piper_wav(bytes: &[u8], cancel: &AtomicBool) -> Result<Vec<u8>, EngineError> {
    const BAD_WAV: EngineError = EngineError::Protocol("Piper returned an unsupported or malformed WAV.");
    verify_wav(bytes).map_err(|_| BAD_WAV)?;
    let read_u16 = |chunk: &[u8], offset| u16::from_le_bytes(chunk[offset..offset + 2].try_into().unwrap());
    let read_u32 = |chunk: &[u8], offset| u32::from_le_bytes(chunk[offset..offset + 4].try_into().unwrap());
    let mut format = None;
    let mut data = None;
    let mut cursor = 12;
    while cursor < bytes.len() {
        let header = bytes.get(cursor..cursor + 8).ok_or(BAD_WAV)?;
        let size = read_u32(header, 4) as usize;
        let start = cursor + 8;
        let end = start.checked_add(size).ok_or(BAD_WAV)?;
        let chunk = bytes.get(start..end).ok_or(BAD_WAV)?;
        cursor = end.checked_add(size & 1).filter(|end| *end <= bytes.len()).ok_or(BAD_WAV)?;
        match &header[..4] {
            b"fmt " if format.is_none() && chunk.len() >= 16 => format = Some(chunk),
            b"data" if data.is_none() && format.is_some() => data = Some(chunk),
            b"fmt " | b"data" => return Err(BAD_WAV),
            _ => {}
        }
    }
    let format = format.ok_or(BAD_WAV)?;
    let data = data.ok_or(BAD_WAV)?;
    let sample_rate = read_u32(format, 4);
    let is_float = match (read_u16(format, 0), read_u16(format, 14)) {
        (1, 16) => false,
        (3, 32) => true,
        _ => return Err(BAD_WAV),
    };
    let width: usize = if is_float { 4 } else { 2 };
    if read_u16(format, 2) != 1 || !(8_000..=48_000).contains(&sample_rate)
        || read_u16(format, 12) != width as u16 || read_u32(format, 8) != sample_rate * width as u32
        || data.is_empty() || data.len() % width != 0
    {
        return Err(BAD_WAV);
    }
    let output_size = data.len() / width * 2;
    let mut pcm = Vec::with_capacity(44 + output_size);
    pcm.extend_from_slice(b"RIFF");
    pcm.extend_from_slice(&(36 + output_size as u32).to_le_bytes());
    pcm.extend_from_slice(b"WAVEfmt ");
    pcm.extend_from_slice(&16u32.to_le_bytes());
    pcm.extend_from_slice(&1u16.to_le_bytes());
    pcm.extend_from_slice(&1u16.to_le_bytes());
    pcm.extend_from_slice(&sample_rate.to_le_bytes());
    pcm.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    pcm.extend_from_slice(&2u16.to_le_bytes());
    pcm.extend_from_slice(&16u16.to_le_bytes());
    pcm.extend_from_slice(b"data");
    pcm.extend_from_slice(&(output_size as u32).to_le_bytes());
    if is_float {
        for (index, frame) in data.chunks_exact(4).enumerate() {
            if index % 16_384 == 0 { check_cancel(cancel)?; }
            let sample = f32::from_le_bytes(frame.try_into().unwrap());
            if !sample.is_finite() { return Err(BAD_WAV); }
            let sample = (sample.clamp(-1.0, 1.0) * 32_768.0).round() as i16;
            pcm.extend_from_slice(&sample.to_le_bytes());
        }
    } else {
        pcm.extend_from_slice(data);
    }
    check_cancel(cancel)?;
    Ok(pcm)
}

#[cfg(test)]
mod piper_wav_tests {
    use super::*;

    fn native_fixture(samples: &[f32]) -> Vec<u8> {
        let length = (samples.len() * 4) as u32;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend_from_slice(&(36 + length).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&3u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&22_050u32.to_le_bytes());
        bytes.extend_from_slice(&88_200u32.to_le_bytes());
        bytes.extend_from_slice(&4u16.to_le_bytes());
        bytes.extend_from_slice(&32u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&length.to_le_bytes());
        for sample in samples { bytes.extend_from_slice(&sample.to_le_bytes()); }
        bytes
    }

    #[test]
    fn native_piper_float32_becomes_pcm16_at_same_sample_rate() {
        let cancel = AtomicBool::new(false);
        let mut input = native_fixture(&[-1.2, -0.5, 0.0, 0.5, 1.2]);
        input.splice(36..36, [b'J', b'U', b'N', b'K', 1, 0, 0, 0, 42, 0]);
        let size = (input.len() - 8) as u32;
        input[4..8].copy_from_slice(&size.to_le_bytes());
        let output = normalize_piper_wav(&input, &cancel).unwrap();
        assert_eq!(&output[20..22], &1u16.to_le_bytes());
        assert_eq!(&output[24..28], &22_050u32.to_le_bytes());
        assert_eq!(&output[34..36], &16u16.to_le_bytes());
        let samples: Vec<_> = output[44..].chunks_exact(2)
            .map(|pair| i16::from_le_bytes(pair.try_into().unwrap())).collect();
        assert_eq!(samples, [-32_768, -16_384, 0, 16_384, 32_767]);
        assert_eq!(normalize_piper_wav(&output, &cancel).unwrap(), output);
    }

    #[test]
    fn rejects_nonfinite_frames_and_invalid_chunk_lengths() {
        let cancel = AtomicBool::new(false);
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(normalize_piper_wav(&native_fixture(&[value]), &cancel).is_err());
        }
        let mut bad = native_fixture(&[0.5]);
        bad[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(normalize_piper_wav(&bad, &cancel).is_err());
        let mut duplicate = native_fixture(&[0.5]);
        duplicate.extend_from_slice(b"data\x00\x00\x00\x00");
        let size = (duplicate.len() - 8) as u32;
        duplicate[4..8].copy_from_slice(&size.to_le_bytes());
        assert!(normalize_piper_wav(&duplicate, &cancel).is_err());
        assert!(matches!(normalize_piper_wav(&native_fixture(&[0.5]), &AtomicBool::new(true)),
            Err(EngineError::Cancelled)));
    }
}

fn open_private(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Result<Self, EngineError> {
        let base = env::temp_dir();
        if !local_absolute(&base) {
            return Err(EngineError::Configuration("The engine temporary directory must be local and absolute."));
        }
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        for _ in 0..32 {
            let seq = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let dir = base.join(format!("soulbot-{}-{seq}", std::process::id()));
            match builder.create(&dir) {
                Ok(()) => return Ok(Self(dir)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(io_at("Could not create private local voice workspace", e)),
            }
        }
        Err(EngineError::Configuration("Could not allocate a local voice workspace."))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

#[cfg(all(windows, not(debug_assertions)))]
fn system_windows_directory() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetWindowsDirectoryW(buffer: *mut u16, capacity: u32) -> u32;
    }
    let mut buffer = vec![0u16; 32_768];
    // The Win32 API writes at most the supplied number of UTF-16 code units.
    let length = unsafe { GetWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    if length == 0 || length as usize >= buffer.len() { return None; }
    let dir = PathBuf::from(OsString::from_wide(&buffer[..length as usize]));
    local_absolute(&dir).then_some(dir)
}

fn command(binary: &Path, scratch: &Path) -> Command {
    let mut command = Command::new(binary);
    command.current_dir(scratch).env_clear().stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(any(not(windows), debug_assertions))]
    {
        // Tokens, proxy URLs, arbitrary PYTHONPATH and engine tool/tunnel flags must not be inherited.
        const ALLOWED: &[&str] = &[
            "PATH","PATHEXT","SYSTEMROOT","WINDIR","SYSTEMDRIVE","COMSPEC","HOME","USERPROFILE",
            "APPDATA","LOCALAPPDATA","PROGRAMDATA","PROGRAMFILES","PROGRAMFILES(X86)","TEMP","TMP",
            "TMPDIR","LANG","LC_ALL","LD_LIBRARY_PATH","DYLD_LIBRARY_PATH","CUDA_PATH",
            "CUDA_VISIBLE_DEVICES","HIP_VISIBLE_DEVICES","ROCR_VISIBLE_DEVICES","GPU_DEVICE_ORDINAL",
        ];
        for (name, value) in env::vars_os() {
            if name.to_str().is_some_and(|s|ALLOWED.iter().any(|key|s.eq_ignore_ascii_case(key))) {
                command.env(name, value);
            }
        }
        // Piper packaged via Python console entry-points must decode stdin as UTF-8 on Windows.
        command.env("PYTHONUTF8", "1").env("PYTHONIOENCODING", "utf-8");
    }
    #[cfg(all(windows, not(debug_assertions)))]
    {
        // Release child processes never inherit user PATH, loader variables, tokens,
        // CUDA overrides or Python settings. Windows DLL discovery uses the EXE's
        // own reviewed directory and the OS. Give tools only private scratch space.
        command.env("TEMP", scratch).env("TMP", scratch);
        if let Some(dir) = system_windows_directory() {
            command.env("SystemRoot", &dir).env("WINDIR", &dir);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}
struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
fn run_engine(
    engine: &'static str,
    mut command: Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<(), EngineError> {
    check_cancel(cancel)?;
    command.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut child = Running(crate::owned_worker::spawn(&mut command).map_err(|err| io_at("Could not launch the local engine", err))?);
    let writer = input.map(|bytes| {
        let mut stdin = child.0.stdin.take().expect("stdin was piped");
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        thread::spawn(move || { let _ = send.send(stdin.write_all(&bytes)); });
        receive
    });
    let start = Instant::now();
    let result = loop {
        if let Err(e) = check_cancel(cancel) { break Err(e); }
        if start.elapsed() >= timeout { break Err(EngineError::TimedOut(engine)); }
        match child.0.try_wait() {
            Ok(Some(status)) if status.success() => break Ok(()),
            Ok(Some(status)) => break Err(EngineError::Exit { engine, code: status.code() }),
            Ok(None) => thread::sleep(POLL_INTERVAL),
            Err(e) => break Err(io_at("Could not wait for the local engine", e)),
        }
    };
    // Kill and reap before waiting for the writer, to unblock a full pipe on cancellation.
    drop(child);
    if let Some(writer) = writer {
        if result.is_ok() {
            loop {
                check_cancel(cancel)?;
                if start.elapsed() >= timeout { return Err(EngineError::TimedOut(engine)); }
                match writer.recv_timeout(POLL_INTERVAL) {
                    Ok(result) => { result.map_err(|err|io_at("Could not send text to the local engine",err))?; break; }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) =>
                        return Err(EngineError::Configuration("Local engine input writer failed.")),
                }
            }
        }
        // On cancellation avoid waiting for a descendant that may have inherited the pipe.
    }
    result
}
fn read_limited(path: &Path, max: usize, stage: &'static str) -> Result<Vec<u8>, EngineError> {
    let mut output = Vec::new();
    File::open(path).map_err(|e| io_at(stage,e))?.take(max as u64 + 1)
        .read_to_end(&mut output).map_err(|e| io_at(stage,e))?;
    if output.len() > max { return Err(EngineError::InvalidInput("Local engine output exceeds its size limit.")); }
    Ok(output)
}

#[derive(Clone, Debug)]
pub struct WhisperConfig {
    pub executable: PathBuf,
    pub model: PathBuf,
    pub language: Option<String>,
}
impl WhisperConfig {
    pub fn transcribe(&self,wav:&[u8],cancel:&AtomicBool)->Result<String,EngineError>{
        self.transcribe_with_hints(wav,&[],cancel)
    }
    pub fn transcribe_with_hints(&self, wav: &[u8], hints:&[String], cancel: &AtomicBool) -> Result<String, EngineError> {
        check_cancel(cancel)?;
        verify_wav(wav)?;
        let language = self.language.as_deref().unwrap_or("auto");
        if language != "auto" && (!(2..=3).contains(&language.len()) || !language.bytes().all(|b|b.is_ascii_lowercase())) {
            return Err(EngineError::Configuration("Whisper language must be auto or a lowercase language code."));
        }
        let executable = local_file(&self.executable, "Configure an absolute, accessible local whisper-cli executable.")?;
        let model = local_file(&self.model, "Configure an absolute, accessible local Whisper model.")?;
        let scratch = Scratch::new()?;
        let audio = scratch.0.join("input.wav");
        let text_prefix = scratch.0.join("transcription");
        open_private(&audio).and_then(|mut file| file.write_all(wav))
            .map_err(|e|io_at("Could not save temporary speech input",e))?;
        let mut cmd = command(&executable,&scratch.0);
        cmd.arg("-m").arg(model).arg("-f").arg(audio).args(["-l",language,"-otxt","-of"]).arg(text_prefix)
            .args(["-nt","-np"]);
        if let Some(prompt)=crate::asr_context::prompt(hints){cmd.arg("--prompt").arg(prompt);}
        run_engine("whisper-cli",cmd,None,WHISPER_TIMEOUT,cancel)?;
        check_cancel(cancel)?;
        let result=read_limited(&scratch.0.join("transcription.txt"),MAX_TRANSCRIPT,"Could not read the Whisper response")?;
        let result=String::from_utf8(result).map_err(|_|EngineError::InvalidInput("Whisper returned invalid UTF-8."))?;
        check_cancel(cancel)?;
        Ok(result.trim().to_owned())
    }
}

#[derive(Clone, Debug)]
pub struct PiperConfig {
    pub executable: PathBuf,
    pub model: PathBuf,
    pub config: Option<PathBuf>,
}
fn add_suffix(path: &Path, suffix: &OsStr) -> PathBuf {
    let mut value = OsString::from(path.as_os_str());
    value.push(suffix);
    PathBuf::from(value)
}
impl PiperConfig {
    pub fn synthesize(&self, text: &str, cancel: &AtomicBool) -> Result<Vec<u8>, EngineError> {
        check_cancel(cancel)?;
        let spoken=crate::talk::normalize_spoken_text(text);
        let text=spoken.as_str();
        if text.is_empty() || text.chars().count()>MAX_TTS_TEXT || text.contains('\0') {
            return Err(EngineError::InvalidInput("Piper requires 1–8,000 characters of text."));
        }
        let executable=local_file(&self.executable,"Configure an absolute, accessible local Piper executable.")?;
        let default_config=add_suffix(&self.model,OsStr::new(".json"));
        let model=local_file(&self.model,"Configure an absolute, accessible local Piper model.")?;
        let config=local_file(self.config.as_ref().unwrap_or(&default_config),"Piper voice configuration is missing or not an absolute local file.")?;
        let scratch=Scratch::new()?;
        let wav_path=scratch.0.join("speech.wav");
        let mut cmd=command(&executable,&scratch.0);
        cmd.arg("-m").arg(model).arg("-f").arg(&wav_path).arg("-c").arg(config);
        let mut input=text.replace(['\n','\r']," ").into_bytes();
        input.push(b'\n');
        run_engine("Piper",cmd,Some(input),PIPER_TIMEOUT,cancel)?;
        check_cancel(cancel)?;
        let wav=read_limited(&wav_path,MAX_WAV,"Could not read the Piper WAV response")?;
        normalize_piper_wav(&wav, cancel)
    }
}

/// Cloned speech may be buffered as a complete phrase by a caller. Apply
/// the existing safety guard here too, over stable 80ms PCM boundaries rather
/// than arbitrary transport-sized packets. This detects waveform repetition
/// and overlong output before a whole unvalidated phrase can be presented.
#[cfg(any(feature="native-http",feature="profiles"))]
pub(crate) struct ClonedPcmGuard {
    guard:crate::SpeechLoopGuard,
    pending:Vec<u8>,
}
#[cfg(any(feature="native-http",feature="profiles"))]
impl ClonedPcmGuard {
    const BLOCK_BYTES:usize=1920*2; // 80ms of mono PCM16 at 24kHz
    pub(crate) fn new(text:&str)->Self{Self{guard:crate::SpeechLoopGuard::new(text),pending:Vec::with_capacity(Self::BLOCK_BYTES)}}
    pub(crate) fn push(&mut self, pcm:&[u8])->Result<Vec<Vec<u8>>,String>{
        if pcm.is_empty()||pcm.len()%2!=0||pcm.len()>48_000{return Err("Invalid cloned PCM packet.".into());}
        self.pending.extend_from_slice(pcm);
        let complete=self.pending.len()/Self::BLOCK_BYTES*Self::BLOCK_BYTES;
        let mut output=Vec::with_capacity(complete/Self::BLOCK_BYTES);
        // Validate every complete block in this packet before giving any of
        // them to the caller. A rejected packet never partially escapes.
        for pcm in self.pending[..complete].chunks_exact(Self::BLOCK_BYTES){
            let wav=cloned_pcm_wave(pcm)?;
            self.guard.observe(&wav)?;
            output.push(wav);
        }
        self.pending.drain(..complete);
        Ok(output)
    }
    pub(crate) fn finish(&mut self)->Result<Option<Vec<u8>>,String>{
        if self.pending.is_empty(){return Ok(None);}
        let pcm=std::mem::take(&mut self.pending);
        // SpeechLoopGuard counts milliseconds; round the final partial
        // millisecond UP for safety, without adding samples to audible PCM.
        let mut checked=pcm.clone();
        checked.resize(checked.len().div_ceil(48)*48,0);
        self.guard.observe(&cloned_pcm_wave(&checked)?)?;
        Ok(Some(cloned_pcm_wave(&pcm)?))
    }
}
#[cfg(any(feature="native-http",feature="profiles"))]
fn cloned_pcm_wave(pcm:&[u8])->Result<Vec<u8>,String>{
    if pcm.is_empty()||pcm.len()%2!=0||pcm.len()>8*1024*1024{return Err("Invalid TTS PCM packet.".into());}
    let length=pcm.len() as u32;
    let mut wav=Vec::with_capacity(44+pcm.len());
    wav.extend_from_slice(b"RIFF");wav.extend_from_slice(&(36+length).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&24000u32.to_le_bytes());wav.extend_from_slice(&48000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");wav.extend_from_slice(&length.to_le_bytes());wav.extend_from_slice(pcm);
    Ok(wav)
}

// Local authenticated LLM. No untrusted API address, remote calls, proxies or redirect.
#[cfg(feature = "native-http")]
mod native_http {
use super::*;
use crate::talk::{ChatMessage, TalkRuntime};
use reqwest::blocking::{Client, Response};
use reqwest::redirect::Policy;
use serde_json::{json, Value};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};
use std::sync::{mpsc, Mutex, MutexGuard, TryLockError};

const LLAMA_START_TIMEOUT: Duration = Duration::from_secs(90);
const LLAMA_REPLY_TIMEOUT: Duration = Duration::from_secs(120);
// Best-effort priming, never on a user turn or a CPU-only model.
const LLAMA_PRIME_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_LLAMA_JSON: usize = 256 * 1024;

#[derive(Clone, Debug)]
pub struct LlamaConfig {
    pub executable:PathBuf,
    pub accelerated_executable:Option<PathBuf>,
    pub model:PathBuf,
    pub model_id:String,
    pub context_size:Option<usize>,
    pub thinking:bool,
}
struct LlamaProcess {
    // Drop order matters; stop the child before removing its key and working directory.
    child:Running,
    _scratch:Scratch,
    endpoint:String,
    api_key:String,
    accelerated:bool,
    inference_primed:bool,
}

pub struct LocalVoiceRuntime {
    pub whisper:WhisperConfig,
    pub llama:LlamaRuntime,
    pub piper:PiperConfig,
}
impl LocalVoiceRuntime {
    pub fn new(whisper:WhisperConfig, llama:LlamaConfig, piper:PiperConfig) -> Result<Self, EngineError> {
        Ok(Self{whisper,llama:LlamaRuntime::new(llama)?,piper})
    }
}
impl TalkRuntime for LocalVoiceRuntime {
    fn transcribe(&self,wav:&[u8],cancel:&AtomicBool)->Result<String,String>{
        self.whisper.transcribe(wav,cancel).map_err(|e|e.to_string())
    }
    fn reply(&self,messages:&[ChatMessage],cancel:&AtomicBool)->Result<String,String>{
        let request=messages.iter().rev().find(|m|m.role=="user").map(|m|m.content.as_str()).unwrap_or("");
        let plan=crate::voice_reply::voice_reply_plan(messages,request);
        self.llama.reply_bounded(&plan.messages,cancel,plan.max_tokens).map_err(|e|e.to_string())
    }
    fn synthesize(&self,text:&str,cancel:&AtomicBool)->Result<Vec<u8>,String>{
        self.piper.synthesize(text,cancel).map_err(|e|e.to_string())
    }
}

/// A catalogue entry already restricted to an installed, local model.
pub struct RoutingCandidate {
    pub id: String,
    pub tier: crate::routing::Tier,
    pub minimum_available_bytes: u64,
}

thread_local! { static GENERATED_LOCAL_MODEL: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) }; }
/// Attribution is confined to the inference thread, not shared across classifiers or sessions.
pub fn generated_local_model()->Option<String>{GENERATED_LOCAL_MODEL.with(|slot|slot.borrow().clone())}

pub struct LlamaRouter {
    active: Mutex<Option<(String, LlamaRuntime)>>,
}

impl Default for LlamaRouter {
    fn default() -> Self {
        Self { active: Mutex::new(None) }
    }
}

impl LlamaRouter {
    pub fn reply(
        &self,
        requested: crate::routing::Tier,
        candidates: &[RoutingCandidate],
        available_bytes: impl Fn() -> u64,
        resolve: impl Fn(&str, &AtomicBool) -> Result<LlamaConfig, String>,
        messages: &[ChatMessage],
        cancel: &AtomicBool,
    ) -> Result<String, String> {
        self.with_model(requested,candidates,available_bytes,resolve,cancel,|model|model.reply(messages,cancel))
    }
    pub fn reply_bounded(
        &self, requested:crate::routing::Tier,candidates:&[RoutingCandidate],
        available_bytes:impl Fn()->u64,resolve:impl Fn(&str,&AtomicBool)->Result<LlamaConfig,String>,
        messages:&[ChatMessage],cancel:&AtomicBool,max_tokens:usize,
    )->Result<String,String>{
        self.with_model(requested,candidates,available_bytes,resolve,cancel,|model|model.reply_bounded(messages,cancel,max_tokens))
    }
    /// Load the fast conversation model without generating an artificial message.
    pub fn warm(
        &self,
        requested: crate::routing::Tier,
        candidates: &[RoutingCandidate],
        available_bytes: impl Fn() -> u64,
        resolve: impl Fn(&str, &AtomicBool) -> Result<LlamaConfig, String>,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        self.with_model(requested,candidates,available_bytes,resolve,cancel,|model|model.warm(cancel))
    }
    /// Prepare exactly the same eligible model as warm(), then prime its
    /// already resident GPU inference graph using a bounded synthetic request.
    /// No conversation history, cloud request, output, or secondary model.
    pub fn warm_inference(
        &self,
        requested: crate::routing::Tier,
        candidates: &[RoutingCandidate],
        available_bytes: impl Fn() -> u64,
        resolve: impl Fn(&str, &AtomicBool) -> Result<LlamaConfig, String>,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        let result=self.with_model(requested,candidates,available_bytes,resolve,cancel,|model|model.warm_inference(None,cancel));
        // Preparation is not a generated conversational reply.
        GENERATED_LOCAL_MODEL.with(|slot|*slot.borrow_mut()=None);
        result
    }
    pub fn reply_stream(
        &self, requested: crate::routing::Tier, candidates: &[RoutingCandidate],
        available_bytes: impl Fn() -> u64,
        resolve: impl Fn(&str, &AtomicBool) -> Result<LlamaConfig,String>,
        messages:&[ChatMessage], cancel:&AtomicBool, emit:&mut dyn FnMut(&str)->Result<(),String>,
    )->Result<String,String>{
        self.reply_stream_inner(requested,candidates,available_bytes,resolve,messages,cancel,None,emit)
    }
    pub fn reply_stream_bounded(
        &self, requested:crate::routing::Tier,candidates:&[RoutingCandidate],
        available_bytes:impl Fn()->u64,resolve:impl Fn(&str,&AtomicBool)->Result<LlamaConfig,String>,
        messages:&[ChatMessage],cancel:&AtomicBool,max_tokens:usize,emit:&mut dyn FnMut(&str)->Result<(),String>,
    )->Result<String,String>{
        self.reply_stream_inner(requested,candidates,available_bytes,resolve,messages,cancel,Some(max_tokens),emit)
    }
    fn reply_stream_inner(
        &self, requested:crate::routing::Tier,candidates:&[RoutingCandidate],
        available_bytes:impl Fn()->u64,resolve:impl Fn(&str,&AtomicBool)->Result<LlamaConfig,String>,
        messages:&[ChatMessage],cancel:&AtomicBool,max_tokens:Option<usize>,emit:&mut dyn FnMut(&str)->Result<(),String>,
    )->Result<String,String>{
        // Never replay a partial answer on a fallback model.
        let mut started=false;
        let result=self.with_model(requested,candidates,available_bytes,resolve,cancel,|model|{
            if started{return Err(EngineError::Protocol("The streamed reply stopped."));}
            let mut forward=|delta:&str| {
                started=true;
                emit(delta).map_err(|_|EngineError::Protocol("The streamed reply was interrupted."))
            };
            let streamed=if let Some(limit)=max_tokens{model.reply_stream_bounded(messages,cancel,limit,&mut forward)}else{model.reply_stream(messages,cancel,&mut forward)};
            match streamed{
                Err(EngineError::Protocol(_)|EngineError::HttpStatus(_)) if !started && !cancel.load(Ordering::Acquire)=>{
                    // Older compatible local servers may not expose SSE. Fallback
                    // only before any audible content; never duplicate partial speech.
                    let text=if let Some(limit)=max_tokens{model.reply_bounded(messages,cancel,limit)?}else{model.reply(messages,cancel)?};
                    started=true;
                    emit(&text).map_err(|_|EngineError::Protocol("The reply was interrupted."))?;
                    Ok(text)
                },
                other=>other
            }
        });
        result
    }
    fn with_model<T>(
        &self,
        requested: crate::routing::Tier,
        candidates: &[RoutingCandidate],
        available_bytes: impl Fn() -> u64,
        resolve: impl Fn(&str, &AtomicBool) -> Result<LlamaConfig, String>,
        cancel: &AtomicBool,
        mut run: impl FnMut(&LlamaRuntime)->Result<T,EngineError>,
    ) -> Result<T, String> {
        use crate::routing::{Decision, Model, Tier, route};
        GENERATED_LOCAL_MODEL.with(|slot|*slot.borrow_mut()=None);
        let stopped = || check_cancel(cancel).map_err(|error| error.to_string());
        let mut active = loop {
            stopped()?;
            match self.active.try_lock() {
                Ok(guard) => break guard,
                Err(TryLockError::WouldBlock) => thread::sleep(POLL_INTERVAL),
                Err(TryLockError::Poisoned(_)) => return Err("Local routing must be restarted.".into()),
            }
        };
        let mut failed = Vec::new();
        let mut last_error = None;
        loop {
            let memory = available_bytes();
            stopped()?;
            let models = candidates.iter().map(|candidate| Model {
                id: &candidate.id,
                tier: candidate.tier,
                installed: !failed.contains(&candidate.id.as_str()),
                fits_budget: active.as_ref().is_some_and(|(id, _)| id == &candidate.id)
                    || candidate.minimum_available_bytes <= memory,
            }).collect::<Vec<_>>();
            let Decision::Model { id, tier, .. } = route(requested, &models) else {
                return Err(last_error.unwrap_or_else(||
                    "No installed local model fits this turn and the available RAM. Check Models for a compatible Fast or Light pack.".into()
                ));
            };
            let candidate = candidates.iter().find(|candidate| candidate.id == id).expect("known model");
            let result = (|| {
                if active.as_ref().is_none_or(|(current, _)| current != id) {
                    // Never start two local model workers at once. Release the old address space first.
                    active.take();
                    if candidate.minimum_available_bytes > available_bytes() {
                        return Err("Not enough available RAM for this model.".into());
                    }
                    let mut config = resolve(id, cancel)?;
                    stopped()?;
                    config.thinking = tier == Tier::Deep;
                    let model = LlamaRuntime::new(config).map_err(|error| error.to_string())?;
                    *active = Some((id.into(), model));
                }
                GENERATED_LOCAL_MODEL.with(|slot|*slot.borrow_mut()=Some(id.to_owned()));
                run(&active.as_ref().expect("local model selected").1)
                    .map_err(|error| error.to_string())
            })();
            stopped()?;
            match result {
                Ok(text) => return Ok(text),
                Err(error) => {
                    GENERATED_LOCAL_MODEL.with(|slot|*slot.borrow_mut()=None);
                    last_error = Some(error);
                    // A broken pack or local engine response does not trigger a cloud call,
                    // download or promotion to Deep. The next eligible candidate is local.
                    active.take();
                    failed.push(id);
                }
            }
        }
    }
}

fn tts_pcm_wave(pcm:&[u8])->Result<Vec<u8>,EngineError>{
    cloned_pcm_wave(pcm).map_err(|_|EngineError::Protocol("Invalid TTS PCM packet."))
}
pub struct LlamaRuntime {
    config:LlamaConfig,
    client:Client,
    server:Mutex<Option<LlamaProcess>>,
    acceleration_failed:AtomicBool,
    audio_projector:Option<PathBuf>,
    // Transport failures disable optional priming for this runtime only.
    prime_disabled:AtomicBool,
}
impl LlamaRuntime {
    pub fn new(config:LlamaConfig) -> Result<Self, EngineError> {
        let id=config.model_id.as_bytes();
        if id.is_empty() || id.len()>128 || !id[0].is_ascii_alphanumeric() ||
            !id.iter().all(|b|b.is_ascii_alphanumeric()||b"._:/-".contains(b)) {
            return Err(EngineError::Configuration("Invalid llama model identifier."));
        }
        if !(512..=131072).contains(&config.context_size.unwrap_or(4096)){
            return Err(EngineError::Configuration("Invalid llama context size."));
        }
        let client=Client::builder().no_proxy().redirect(Policy::none()).timeout(LLAMA_REPLY_TIMEOUT).build()
            .map_err(|_|EngineError::Configuration("Could not initialize the local llama HTTP client."))?;
        Ok(Self{config,client,server:Mutex::new(None),acceleration_failed:AtomicBool::new(false),audio_projector:None,prime_disabled:AtomicBool::new(false)})
    }
    /// A separately resident, explicitly selected local audio model. No remote
    /// media URLs, arbitrary prompts, or credentials from the user interface.
    pub fn new_audio(config:LlamaConfig,projector:PathBuf)->Result<Self,EngineError>{
        local_file(&projector,"Configure an absolute local ASR projector.")?;
        let mut runtime=Self::new(config)?;
        runtime.audio_projector=Some(projector);
        Ok(runtime)
    }
    fn lock(&self,cancel:&AtomicBool)->Result<MutexGuard<'_,Option<LlamaProcess>>,EngineError>{
        loop {
            check_cancel(cancel)?;
            match self.server.try_lock() {
                Ok(state)=>return Ok(state),
                Err(TryLockError::WouldBlock)=>thread::sleep(POLL_INTERVAL),
                Err(TryLockError::Poisoned(_))=>return Err(EngineError::Configuration("Local llama state must be restarted.")),
            }
        }
    }
    fn start(&self,cancel:&AtomicBool)->Result<LlamaProcess,EngineError>{
        check_cancel(cancel)?;
        if let Some(executable)=self.config.accelerated_executable.as_ref().filter(|_|!self.acceleration_failed.load(Ordering::Acquire)){
            match self.start_executable(executable,true,cancel){
                Ok(process)=>return Ok(process),
                Err(_)=>{check_cancel(cancel)?;self.acceleration_failed.store(true,Ordering::Release);}
            }
        }
        self.start_executable(&self.config.executable,false,cancel)
    }
    fn start_executable(&self,path:&Path,accelerated:bool,cancel:&AtomicBool)->Result<LlamaProcess,EngineError>{
        check_cancel(cancel)?;
        let executable=local_file(path,"Configure an absolute, accessible local llama-server executable.")?;
        let model=local_file(&self.config.model,"Configure an absolute, accessible local GGUF model.")?;
        let scratch=Scratch::new()?;
        let key_path=scratch.0.join("local.key");
        let mut secret=[0u8;32];
        getrandom::fill(&mut secret).map_err(|_|EngineError::Configuration("Could not generate local llama authentication key."))?;
        let api_key=secret.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("");
        open_private(&key_path).and_then(|mut file|writeln!(file,"{api_key}")).map_err(|e|io_at("Could not save local llama key",e))?;
        let port={
            let reservation=TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST,0)).map_err(|e|io_at("Could not reserve a loopback port",e))?;
            reservation.local_addr().map_err(|e|io_at("Could not read the reserved loopback port",e))?.port()
        };
        let endpoint=format!("http://127.0.0.1:{port}");
        check_cancel(cancel)?;
        let mut cmd=command(&executable,&scratch.0);
        cmd.stdin(Stdio::null()).arg("--model").arg(model).arg("--alias").arg(&self.config.model_id)
            .arg("--ctx-size").arg(self.config.context_size.unwrap_or(4096).to_string())
            .args(["--host","127.0.0.1","--port"]).arg(port.to_string()).arg("--api-key-file")
            .arg(key_path).args(["--no-webui","--parallel","1"]);
        // One private request stream per model process. Reserve CPU headroom
        // for full-duplex capture and the independent CPU voice worker.
        let logical=thread::available_parallelism().map(|n|n.get()).unwrap_or(4);
        let budget=if accelerated{logical.saturating_sub(2).clamp(1,4)}else{(logical/2).clamp(1,8)};
        let batch=if accelerated{logical.saturating_sub(2).clamp(1,6)}else{budget};
        cmd.arg("--threads").arg(budget.to_string()).arg("--threads-batch").arg(batch.to_string());
        // The pinned Vulkan build uses device-aware fitting. CPU remains an
        // independent executable and cannot accidentally use an untrusted backend.
        if let Some(projector)=self.audio_projector.as_ref(){
            cmd.arg("--mmproj").arg(local_file(projector,"Configure an absolute local ASR projector.")?);
        }
        if accelerated {
            cmd.args(["--n-gpu-layers","auto","--fit","on"]);
        }else if self.audio_projector.is_some(){
            // The CPU runtime is independent, including its projector.
            cmd.args(["--n-gpu-layers","0","--no-mmproj-offload"]);
        }
        let mut child=Running(crate::owned_worker::spawn(&mut cmd).map_err(|e|io_at("Could not launch local llama-server",e))?);
        let start=Instant::now();
        loop {
            check_cancel(cancel)?;
            if start.elapsed()>=if accelerated{Duration::from_secs(20)}else{LLAMA_START_TIMEOUT} { return Err(EngineError::TimedOut("llama-server startup")); }
            if let Some(status)=child.0.try_wait().map_err(|e|io_at("Could not check local llama-server",e))?{
                return Err(EngineError::Exit{engine:"llama-server",code:status.code()});
            }
            let ready=self.client.get(format!("{endpoint}/v1/models")).bearer_auth(&api_key)
                .timeout(Duration::from_millis(650)).send().ok().and_then(|response|bounded_json(response).ok())
                .and_then(|payload|payload.get("data").and_then(Value::as_array).map(|models|
                    models.iter().any(|entry|entry.get("id").and_then(Value::as_str)==Some(self.config.model_id.as_str())
                ))).unwrap_or(false);
            check_cancel(cancel)?;
            if ready {return Ok(LlamaProcess{child,_scratch:scratch,endpoint,api_key,accelerated,inference_primed:false});}
            thread::sleep(Duration::from_millis(85));
        }
    }
    pub fn is_accelerated(&self)->bool{
        self.server.lock().ok().and_then(|state|state.as_ref().map(|live|live.accelerated)).unwrap_or(false)
    }
    pub fn warm(&self,cancel:&AtomicBool)->Result<(),EngineError>{
        let mut server=self.lock(cancel)?;
        if let Some(running)=server.as_mut() {
            if running.child.0.try_wait().map_err(|e|io_at("Could not check local llama-server",e))?.is_some(){server.take();}
        }
        if server.is_none(){*server=Some(self.start(cancel)?);}
        Ok(())
    }
    /// Optional first-inference preparation for an already selected local
    /// conversation model or native ASR. CPU-only and thinking models skip
    /// the artificial inference; their normal load-only warmup is unchanged.
    /// The fixed waveform/text never enters memory, transcripts, or TTS.
    pub fn warm_inference(&self,language:Option<&str>,cancel:&AtomicBool)->Result<(),EngineError>{
        self.warm(cancel)?;
        if self.config.thinking || self.prime_disabled.load(Ordering::Acquire){return Ok(());}
        let mut server=self.lock(cancel)?;
        let live=server.as_mut().ok_or(EngineError::Protocol("Local llama-server not ready."))?;
        if !live.accelerated || live.inference_primed{return Ok(());}
        live.inference_primed=true; // at most one attempt per resident process
        let (endpoint,api_key,client)=(live.endpoint.clone(),live.api_key.clone(),self.client.clone());
        let request=if self.audio_projector.is_some(){
            let wav=synthetic_prime_wave();
            let boundary="soulbot-local-synthetic-prime";
            let mut body=Vec::with_capacity(wav.len()+512);
            let language=language.filter(|lang|(2..=3).contains(&lang.len())&&lang.bytes().all(|b|b.is_ascii_lowercase()));
            for (name,value) in [("model",Some(self.config.model_id.as_str())),("response_format",Some("json")),("language",language),("max_tokens",Some("8"))]{
                if let Some(value)=value{
                    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
                }
            }
            body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"synthetic.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
            body.extend_from_slice(&wav);
            body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            client.post(format!("{endpoint}/v1/audio/transcriptions"))
                .header("Content-Type",format!("multipart/form-data; boundary={boundary}")).body(body)
        }else{
            client.post(format!("{endpoint}/v1/chat/completions")).json(&json!({
                "model":self.config.model_id,"messages":[{"role":"user","content":format!("Local engine warm-up only. {} Reply with the single word OK.", "The quick brown fox jumps over the lazy dog. ".repeat(20))}],
                "stream":false,"cache_prompt":false,"max_tokens":3,
                "chat_template_kwargs":{"enable_thinking":false}
            }))
        }.bearer_auth(api_key).timeout(LLAMA_PRIME_TIMEOUT);
        let (send,recv)=mpsc::sync_channel(1);
        // Keep the receiver cancellation-responsive even if the local driver
        // is slow. A failed/unsupported response is not a failed model.
        if thread::Builder::new().name("soulbot-local-prime".into()).spawn(move||{
            let completed=request.send().ok().is_some_and(|response|{
                if !response.status().is_success(){return true;}
                bounded_json(response).is_ok()
            });
            let _=send.send(completed);
        }).is_err(){return Ok(());}
        let start=Instant::now();
        loop{
            if let Err(error)=check_cancel(cancel){server.take();return Err(error);}
            if start.elapsed()>=LLAMA_PRIME_TIMEOUT{break;}
            match recv.recv_timeout(POLL_INTERVAL){
                Ok(true)=>{check_cancel(cancel)?;return Ok(());}
                Ok(false)|Err(mpsc::RecvTimeoutError::Disconnected)=>break,
                Err(mpsc::RecvTimeoutError::Timeout)=>{},
            }
        }
        // An uncertain or timed-out request might still occupy the sole
        // server slot. Retire that exact child rather than leave a background
        // generation running. Restore load-only readiness once, never retry
        // a synthetic inference or promote the model to another tier.
        server.take();drop(server);
        self.prime_disabled.store(true,Ordering::Release);
        check_cancel(cancel)?;
        self.warm(cancel)
    }
    pub fn transcribe_audio(&self,wav:&[u8],language:Option<&str>,cancel:&AtomicBool)->Result<String,EngineError>{
        self.transcribe_audio_with_hints(wav,language,&[],cancel)
    }
    pub fn transcribe_audio_with_hints(&self,wav:&[u8],language:Option<&str>,hints:&[String],cancel:&AtomicBool)->Result<String,EngineError>{
        let context=crate::asr_context::prompt(hints);
        check_cancel(cancel)?;
        if self.audio_projector.is_none(){return Err(EngineError::Configuration("Local audio model is not configured."));}
        let format=crate::validate_wave(wav).map_err(|_|EngineError::InvalidInput("Invalid local speech WAV."))?;
        if format.channels!=1||format.sample_rate!=16000||format.frames>30*16000||
            language.is_some_and(|lang|!(2..=3).contains(&lang.len())||!lang.bytes().all(|b|b.is_ascii_lowercase())){
            return Err(EngineError::InvalidInput("Expected a bounded 16 kHz mono speech WAV and supported language code."));
        }
        // Exactly the same authenticated, private loopback lifecycle as the
        // text model. The two instances may be resident independently.
        for _ in 0..2 {
            self.warm(cancel)?;
            let mut server=self.lock(cancel)?;
            let live=server.as_ref().ok_or(EngineError::Protocol("Local audio server is not ready."))?;
            let accelerated=live.accelerated;
            let (endpoint,api_key,client)=(live.endpoint.clone(),live.api_key.clone(),self.client.clone());
            let mut nonce=[0u8;16];getrandom::fill(&mut nonce).map_err(|_|EngineError::Configuration("Could not create a local audio request."))?;
            let boundary=format!("soulbot-{}",nonce.iter().map(|b|format!("{b:02x}")).collect::<String>());
            let mut body=Vec::with_capacity(wav.len()+512);
            for (name,value) in [("model",Some(self.config.model_id.as_str())),("response_format",Some("json")),("language",language),("prompt",context.as_deref())]{
                if let Some(value)=value{
                    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
                }
            }
            body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"utterance.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
            body.extend_from_slice(wav);body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
            let (send,recv)=mpsc::sync_channel(1);
            let requested_language=language.map(str::to_owned);
            thread::Builder::new().name("soulbot-local-asr".into()).spawn(move||{
                let result=(||{
                    let response=client.post(format!("{endpoint}/v1/audio/transcriptions")).bearer_auth(api_key)
                        .header("Content-Type",format!("multipart/form-data; boundary={boundary}")).body(body).send()
                        .map_err(|_|EngineError::Protocol("Local audio inference request failed."))?;
                    let value=bounded_json(response)?;
                    let text=value.get("text").and_then(Value::as_str)
                        .ok_or(EngineError::Protocol("Local audio server returned no transcript field."))?;
                    clean_asr_text(text,requested_language.as_deref())
                })();
                let _=send.send(result);
            }).map_err(|e|io_at("Could not run local ASR worker",e))?;
            let start=Instant::now();
            let result=loop{
                if let Err(error)=check_cancel(cancel){break Err(error);}
                if start.elapsed()>=LLAMA_REPLY_TIMEOUT{break Err(EngineError::TimedOut("local ASR inference"));}
                match recv.recv_timeout(POLL_INTERVAL){
                    Ok(result)=>break result,
                    Err(mpsc::RecvTimeoutError::Timeout)=>{},
                    Err(mpsc::RecvTimeoutError::Disconnected)=>break Err(EngineError::Protocol("Local audio worker stopped unexpectedly.")),
                }
            };
            if result.is_ok()&&!cancel.load(Ordering::Acquire){
                if let Some(live)=server.as_mut(){live.inference_primed=true;}
                return result;
            }
            server.take();
            check_cancel(cancel)?;
            if accelerated{self.acceleration_failed.store(true,Ordering::Release);continue;}
            return result;
        }
        Err(EngineError::Protocol("Local audio acceleration and CPU fallback failed."))
    }

    /// Private, authenticated PCM streaming for a separately loaded TTS model.
    /// Reference data is an explicitly selected local voice, never a URL.
    /// Only call after qualifying the exact model/backend pair.
    pub fn synthesize_clone_audio_stream(&self,text:&str,language:Option<&str>,reference:&[u8],
        transcript:Option<&str>,cancel:&AtomicBool,emit:&mut dyn FnMut(&[u8])->Result<(),EngineError>)->Result<(),EngineError>{
        use base64::{Engine as _,engine::general_purpose::STANDARD};
        check_cancel(cancel)?;
        let spoken=crate::talk::normalize_spoken_text(text);
        let text=spoken.as_str();
        let fmt=crate::validate_wave(reference).map_err(|_|EngineError::InvalidInput("Invalid local voice reference."))?;
        if self.audio_projector.is_none(){return Err(EngineError::Configuration("Local cloned voice codec is not configured."));}
        if fmt.channels!=1||!matches!(fmt.sample_rate,16000|24000)
            ||fmt.frames<3*fmt.sample_rate as usize||fmt.frames>30*fmt.sample_rate as usize{
            return Err(EngineError::InvalidInput("Cloned voice reference must contain 3–30 seconds of mono PCM16 at 16 or 24 kHz."));
        }
        if text.is_empty()||text.len()>800||text.chars().any(char::is_control){
            return Err(EngineError::InvalidInput("Cloned voice text is empty, unsupported or exceeds its size limit."));
        }
        if transcript.is_some_and(|t|t.len()>1500||t.chars().any(char::is_control)){
            return Err(EngineError::InvalidInput("Cloned voice reference transcript is invalid."));
        }
        if language.is_some_and(|l|!matches!(l,"it"|"en"|"de"|"fr"|"es"|"pt"|"ru"|"ja"|"ko"|"zh")){
            return Err(EngineError::InvalidInput("The selected language is not supported by this cloned voice."));
        }
        let mut body=json!({"model":self.config.model_id,"input":text,"speaker_ref_b64":STANDARD.encode(reference),
            "response_format":"pcm","stream_format":"audio","seed":42,"n_predict":(text.chars().count()*6).clamp(192,1024)});
        if let Some(lang)=language{body["lang"]=json!(lang);}
        if let Some(transcript)=transcript.filter(|t|!t.trim().is_empty()){body["speaker_ref_text"]=json!(transcript);}
        for _ in 0..2 {
            self.warm(cancel)?;
            let mut state=self.lock(cancel)?;
            let live=state.as_ref().ok_or(EngineError::Protocol("Local voice server is not ready."))?;
            let accelerated=live.accelerated;
            let (endpoint,api_key,client,body)=(live.endpoint.clone(),live.api_key.clone(),self.client.clone(),body.clone());
            let (send,recv)=mpsc::sync_channel(8);
            thread::Builder::new().name("soulbot-local-tts-stream".into()).spawn(move||{
                let result=(||->Result<(),EngineError>{
                    let mut response=client.post(format!("{endpoint}/v1/audio/speech")).bearer_auth(api_key)
                        .json(&body).send().map_err(|_|EngineError::Protocol("Local voice inference request failed."))?;
                    if !response.status().is_success(){return Err(EngineError::HttpStatus(response.status().as_u16()));}
                    let mime=response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|h|h.to_str().ok()).unwrap_or("");
                    let normalized=mime.to_ascii_lowercase().replace(' ',"");
                    // Qwen3-TTS generates 24 kHz mono. Refuse float or mismatched
                    // PCM since interpreting bytes as samples would corrupt speech.
                    let parts=normalized.split(';').collect::<Vec<_>>();
                    if parts.first()!=Some(&"audio/pcm")||!parts.contains(&"rate=24000")
                        ||parts.iter().any(|p|(p.starts_with("channels=")&&*p!="channels=1")||
                          (p.starts_with("bits=")&&*p!="bits=16")||(p.starts_with("encoding=")&&*p!="encoding=signed-int")){
                        return Err(EngineError::Protocol("Local voice server returned an unexpected PCM format."));
                    }
                    let mut total=0usize;
                    let mut buf=[0u8;8192];
                    let mut carry=None;
                    loop{
                        let n=response.read(&mut buf).map_err(|_|EngineError::Protocol("Could not read local speech stream."))?;
                        if n==0{break;}
                        total=total.checked_add(n).filter(|n|*n<=8*1024*1024)
                            .ok_or(EngineError::Protocol("Local speech stream exceeded its limit."))?;
                        let mut pcm=Vec::with_capacity(n+1);
                        if let Some(byte)=carry.take(){pcm.push(byte);}
                        pcm.extend_from_slice(&buf[..n]);
                        if pcm.len()%2!=0{carry=pcm.pop();}
                        if !pcm.is_empty(){
                            send.send(Ok(Some(tts_pcm_wave(&pcm)?))).map_err(|_|EngineError::Cancelled)?;
                        }
                    }
                    if total==0||carry.is_some(){return Err(EngineError::Protocol("Local voice stream was empty or truncated."));}
                    Ok(())
                })();
                let _=send.send(result.map(|()|None));
            }).map_err(|e|io_at("Could not start local TTS worker",e))?;
            let started=Instant::now();
            let mut played=false;
            let mut loop_guard=ClonedPcmGuard::new(text);
            let result=(||->Result<(),EngineError>{
                loop{
                    check_cancel(cancel)?;
                    if started.elapsed()>=LLAMA_REPLY_TIMEOUT{return Err(EngineError::TimedOut("local TTS inference"));}
                    match recv.recv_timeout(POLL_INTERVAL){
                        Ok(Ok(Some(wav)))=>{
                            for block in loop_guard.push(&wav[44..]).map_err(EngineError::VoiceOutput)?{
                                check_cancel(cancel)?;played=true;emit(&block)?;
                            }
                        },
                        Ok(Ok(None))=>{
                            if let Some(tail)=loop_guard.finish().map_err(EngineError::VoiceOutput)?{
                                check_cancel(cancel)?;played=true;emit(&tail)?;
                            }
                            return if played{Ok(())}else{Err(EngineError::Protocol("Local voice produced no playable audio."))};
                        },
                        Ok(Err(err))=>return Err(err),
                        Err(mpsc::RecvTimeoutError::Timeout)=>{},
                        Err(mpsc::RecvTimeoutError::Disconnected)=>return Err(EngineError::Protocol("Local voice worker stopped unexpectedly.")),
                    }
                }
            })();
            if result.is_ok()&&!cancel.load(Ordering::Acquire){return result;}
            state.take();drop(recv);
            check_cancel(cancel)?;
            // Never speak duplicate text after an audible packet escaped.
            if played||!accelerated||matches!(&result,Err(EngineError::VoiceOutput(_))){return result;}
            self.acceleration_failed.store(true,Ordering::Release);
        }
        Err(EngineError::Protocol("Local voice acceleration and CPU fallback failed."))
    }

    pub fn reply(&self,messages:&[ChatMessage],cancel:&AtomicBool)->Result<String,EngineError>{
        self.reply_bounded(messages,cancel,if self.config.thinking{1536}else{512})
    }
    pub fn reply_bounded(&self,messages:&[ChatMessage],cancel:&AtomicBool,max_tokens:usize)->Result<String,EngineError>{
        check_cancel(cancel)?;
        if messages.is_empty() || messages.len()>64 ||
            messages.iter().any(|m|!matches!(m.role,"system"|"user"|"assistant")||m.content.len()>32_768) ||
            messages.iter().map(|m|m.content.len()).sum::<usize>()>131_072 {
            return Err(EngineError::InvalidInput("Invalid or oversized llama message list."));
        }
        let mut server=self.lock(cancel)?;
        if let Some(running)=server.as_mut() {
            if running.child.0.try_wait().map_err(|e|io_at("Could not check local llama-server",e))?.is_some(){server.take();}
        }
        if server.is_none(){*server=Some(self.start(cancel)?);}
        let live=server.as_ref().expect("llama server started");
        let spoken=crate::voice_reply::spoken_request(messages);
        let messages:Vec<_>=messages.iter().map(|m|json!({"role":m.role,"content":m.content})).collect();
        let output_budget=max_tokens.clamp(1,1536);
        let body=json!({"model":self.config.model_id,"messages":messages,"stream":false,"max_tokens":output_budget,
            "chat_template_kwargs":{"enable_thinking":self.config.thinking}});
        let endpoint=live.endpoint.clone();
        let api_key=live.api_key.clone();
        let client=self.client.clone();
        let (send,recv)=mpsc::sync_channel(1);
        thread::Builder::new().name("soulbot-local-llama".into()).spawn(move||{
            let result=(||{
                let response=client.post(format!("{endpoint}/v1/chat/completions")).bearer_auth(api_key)
                    .json(&body).send().map_err(|_|EngineError::Protocol("Local llama-server inference request failed."))?;
                let value=bounded_json(response)?;
                let text=value.pointer("/choices/0/message/content").and_then(Value::as_str).map(str::trim).filter(|s|!s.is_empty())
                    .ok_or(EngineError::Protocol("Local llama-server returned no text."))?;
                if spoken && value.pointer("/choices/0/finish_reason").and_then(Value::as_str)==Some("length"){
                    let mut tail=crate::voice_reply::SpokenTail::default();
                    return Ok(tail.push(text)+&tail.finish(true));
                }
                Ok(text.to_owned())
            })();
            let _=send.send(result);
        }).map_err(|e|io_at("Could not run local llama inference worker",e))?;
        let start=Instant::now();
        loop{
            if let Err(e)=check_cancel(cancel){
                // Stop the pending generation promptly, including servers that ignore a closed socket.
                server.take();return Err(e);
            }
            if start.elapsed()>=LLAMA_REPLY_TIMEOUT{
                server.take();return Err(EngineError::TimedOut("llama-server inference"));
            }
            match recv.recv_timeout(POLL_INTERVAL){
                Ok(result)=>{
                    if let Err(e)=check_cancel(cancel){server.take();return Err(e);}
                    if result.is_ok(){if let Some(live)=server.as_mut(){live.inference_primed=true;}}
                    return result;
                }
                Err(mpsc::RecvTimeoutError::Timeout)=>{},
                Err(mpsc::RecvTimeoutError::Disconnected)=>{
                    server.take();return Err(EngineError::Protocol("The local llama inference worker stopped unexpectedly."));
                }
            }
        }
    }
    pub fn reply_stream(&self,messages:&[ChatMessage],cancel:&AtomicBool,emit:&mut dyn FnMut(&str)->Result<(),EngineError>)->Result<String,EngineError>{
        self.reply_stream_bounded(messages,cancel,if self.config.thinking{1536}else{256},emit)
    }
    pub fn reply_stream_bounded(&self,messages:&[ChatMessage],cancel:&AtomicBool,max_tokens:usize,emit:&mut dyn FnMut(&str)->Result<(),EngineError>)->Result<String,EngineError>{
        check_cancel(cancel)?;
        if messages.is_empty() || messages.len()>64 || messages.iter().any(|m|!matches!(m.role,"system"|"user"|"assistant")||m.content.len()>32_768) || messages.iter().map(|m|m.content.len()).sum::<usize>()>131_072 {
            return Err(EngineError::InvalidInput("Invalid or oversized llama message list."));
        }
        self.warm(cancel)?;
        let mut server=self.lock(cancel)?;
        let live=server.as_ref().ok_or(EngineError::Protocol("Local llama-server not ready."))?;
        let spoken=crate::voice_reply::spoken_request(messages);
        let messages:Vec<_>=messages.iter().map(|m|json!({"role":m.role,"content":m.content})).collect();
        let body=json!({"model":self.config.model_id,"messages":messages,"stream":true,"cache_prompt":true,
            "max_tokens":max_tokens.clamp(1,1536),
            "chat_template_kwargs":{"enable_thinking":self.config.thinking}});
        let (endpoint,api_key,client)=(live.endpoint.clone(),live.api_key.clone(),self.client.clone());
        let (send,recv)=mpsc::sync_channel(32);
        thread::Builder::new().name("soulbot-local-stream".into()).spawn(move||{
            let result=(||{
                let response=client.post(format!("{endpoint}/v1/chat/completions")).bearer_auth(api_key).json(&body).send()
                    .map_err(|_|EngineError::Protocol("Local llama-server streaming request failed."))?;
                if !response.status().is_success(){return Err(EngineError::HttpStatus(response.status().as_u16()));}
                // Bound the entire event stream. Only content deltas are spoken; hidden
                // reasoning and other server fields never enter the audible output.
                use std::io::{BufRead,BufReader};
                let reader=BufReader::new(response.take(MAX_LLAMA_JSON as u64));
                let mut length_limited=false;
                for line in reader.lines() {
                    let line=line.map_err(|_|EngineError::Protocol("Could not read local stream."))?;
                    let Some(data)=line.strip_prefix("data:").map(str::trim) else {continue};
                    if data=="[DONE]"{return Ok(length_limited);}
                    let payload:Value=serde_json::from_str(data).map_err(|_|EngineError::Protocol("Invalid local stream event."))?;
                    length_limited |= payload.pointer("/choices/0/finish_reason").and_then(Value::as_str)==Some("length");
                    if let Some(delta)=payload.pointer("/choices/0/delta/content").and_then(Value::as_str).filter(|s|!s.is_empty()) {
                        send.send(Ok((Some(delta.to_owned()),false))).map_err(|_|EngineError::Cancelled)?;
                    }
                }
                Err(EngineError::Protocol("Local stream ended without completion."))
            })();
            let _=send.send(result.map(|limited|(None,limited)));
        }).map_err(|e|io_at("Could not run local streaming worker",e))?;
        let start=Instant::now();
        let result=(||{
            let mut text=String::new();
            let mut tail=crate::voice_reply::SpokenTail::default();
            let mut seen_bytes=0usize;
            loop {
                check_cancel(cancel)?;
                if start.elapsed()>=LLAMA_REPLY_TIMEOUT{return Err(EngineError::TimedOut("llama-server inference"));}
                match recv.recv_timeout(POLL_INTERVAL) {
                    Ok(Ok((Some(delta),_)))=>{
                        seen_bytes+=delta.len();
                        if seen_bytes>MAX_LLAMA_JSON{return Err(EngineError::Protocol("Local streamed reply is too large."));}
                        let ready=if spoken{tail.push(&delta)}else{delta};
                        if !ready.is_empty(){text.push_str(&ready);emit(&ready)?;}
                    }
                    Ok(Ok((None,limited)))=>{
                        let ready=tail.finish(limited);
                        if !ready.is_empty(){text.push_str(&ready);emit(&ready)?;}
                        return Ok(text);
                    },
                    Ok(Err(error))=>return Err(error),
                    Err(mpsc::RecvTimeoutError::Timeout)=>{},
                    Err(mpsc::RecvTimeoutError::Disconnected)=>return Err(EngineError::Protocol("Local stream worker stopped.")),
                }
            }
        })();
        if result.is_err(){ server.take(); }else if let Some(live)=server.as_mut(){live.inference_primed=true;}
        result
    }

}

/// Deterministic non-speech waveform: 0.96 seconds, 16kHz mono PCM. Never
/// derived from a microphone, stored recording, model or external asset.
#[cfg(feature="native-http")]
fn synthetic_prime_wave()->Vec<u8>{
    const FRAMES:usize=15_360;
    let len=(FRAMES*2) as u32;
    let mut wav=Vec::with_capacity(44+len as usize);
    wav.extend_from_slice(b"RIFF");wav.extend_from_slice(&(36+len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&16000u32.to_le_bytes());wav.extend_from_slice(&32000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");wav.extend_from_slice(&len.to_le_bytes());
    for i in 0..FRAMES{
        let t=i as f32/16000.;let envelope=(t*12.).min(1.).min((0.96-t)*12.);
        let sample=((std::f32::consts::TAU*230.*t).sin()+0.3*(std::f32::consts::TAU*510.*t).sin())*650.*envelope;
        wav.extend_from_slice(&(sample as i16).to_le_bytes());
    }
    wav
}
fn clean_asr_text(raw:&str,requested:Option<&str>)->Result<String,EngineError>{
    // Certain Qwen ASR GGUF chat templates include a language header.
    // Strip only a recognized leading metadata marker; never emit markup as
    // spoken words. A genuinely empty transcript remains empty.
    let text=raw.trim();
    let text=if let Some((header,value))=text.split_once("<asr_text>"){
        if !header.trim().is_empty()&&!header.trim().starts_with("language "){
            return Err(EngineError::Protocol("Unexpected local ASR metadata."));
        }
        // The ASR model may still emit detected-language metadata even when
        // a language is forced. Do not treat an explicit contradictory tag
        // (e.g. Spanish or Chinese in Italian mode) as a valid utterance.
        if let (Some(wanted),Some(detected))=(requested,header.trim().strip_prefix("language ")){
            let language_codes=[("italian","it"),("english","en"),("german","de"),("french","fr"),("spanish","es"),("portuguese","pt"),("russian","ru"),("japanese","ja"),("chinese","zh"),("korean","ko"),("arabic","ar"),("hindi","hi"),("dutch","nl"),("polish","pl"),("turkish","tr"),("swedish","sv"),("romanian","ro"),("czech","cs"),("greek","el"),("cantonese","yue"),("indonesian","id"),("thai","th"),("vietnamese","vi"),("malay","ms"),("danish","da"),("finnish","fi"),("filipino","fil"),("persian","fa"),("hungarian","hu"),("macedonian","mk")];
            if language_codes.iter().find(|(name,code)|detected.trim().eq_ignore_ascii_case(name)||detected.trim().eq_ignore_ascii_case(code)).is_some_and(|(_,code)|*code!=wanted){return Ok(String::new());}
        }
        value.trim()
    }else{text};
    if text.len()>32_768||text.contains("<asr_text>"){return Err(EngineError::Protocol("Invalid local transcript."));}
    Ok(text.to_owned())
}
#[cfg(test)]
mod local_asr_tests{
    use super::*;
    #[test]fn qwen_metadata_is_not_transcribed(){
        assert_eq!(clean_asr_text("language Italian<asr_text>Ciao, come stai?",Some("it")).unwrap(),"Ciao, come stai?");
        assert_eq!(clean_asr_text("Ciao",Some("it")).unwrap(),"Ciao");
        assert_eq!(clean_asr_text("",None).unwrap(),"");
        assert!(clean_asr_text("unexpected<asr_text>Ciao",None).is_err());
        assert_eq!(clean_asr_text("language Spanish<asr_text>Hola",Some("it")).unwrap(),"");
        assert_eq!(clean_asr_text("language Chinese<asr_text>啊",Some("it")).unwrap(),"");
        assert_eq!(clean_asr_text("language Spanish<asr_text>Hola",None).unwrap(),"Hola");
    }
}

fn bounded_json(response:Response)->Result<Value,EngineError>{
    if !response.status().is_success(){return Err(EngineError::HttpStatus(response.status().as_u16()));}
    let mut blob=Vec::new();
    response.take(MAX_LLAMA_JSON as u64+1).read_to_end(&mut blob).map_err(|_|EngineError::Protocol("Could not read local llama response."))?;
    if blob.len()>MAX_LLAMA_JSON{ return Err(EngineError::Protocol("Local llama response is too large.")); }
    serde_json::from_slice(&blob).map_err(|_|EngineError::Protocol("Local llama response is not valid JSON."))
}

}
#[cfg(feature = "native-http")]
pub use native_http::{LlamaConfig, LlamaRouter, LlamaRuntime, LocalVoiceRuntime, RoutingCandidate, generated_local_model};

