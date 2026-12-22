//! Optional local Pocket TTS named Italian voice. Official pinned runtime v4.0.1.
//! Caller must resolve all executable and model files with the digest-verified
//! package catalogue; never pass renderer paths. No HTTP listener, no cloning.
use std::{
    fs::{self, OpenOptions}, io::{self, Read, Write},
    path::{Component, Path, PathBuf}, process::{Child, Command, Stdio},
    sync::{atomic::{AtomicBool, AtomicU64, Ordering}, mpsc}, thread,
    time::{Duration, Instant},
};
const RATE: u32 = 24_000;
const LIMIT: usize = RATE as usize * 30 * 2;
const BLOCK: usize = RATE as usize * 2 * 80 / 1000;
// Official Windows v4.0.1 stdout appends a final 44-byte WAV header
// containing the real PCM length after streaming the samples. Retain the
// trailer plus 10 ms of samples until EOF; never interpret metadata as sound.
const TAIL_BYTES: usize = RATE as usize * 2 * 10 / 1000;
const WAV_HEADER_BYTES: usize = 44;
const HOLD_BYTES: usize = TAIL_BYTES + WAV_HEADER_BYTES;
const TIMEOUT: Duration = Duration::from_secs(90);
static NEXT: AtomicU64 = AtomicU64::new(0);
const MODEL: &str = "model.safetensors";
const TOKENIZER: &str = "tokenizer.json";
const VOICE: &str = "embeddings/giovanni.safetensors";
const RUNTIME_SHA: &str = "813cabfc2f8fc7a4e5310deda6025426b3164610dd9f3c3098a6078e5cc1895a";
const CONFIG: &str = include_str!("pocket_italian_local.yaml");
#[derive(Clone, Debug)]
pub struct PocketTtsConfig {
    pub executable: PathBuf,
    pub model_dir: PathBuf,
    pub cache: PathBuf,
}
pub struct PocketTts { config: PocketTtsConfig }

fn checked(path: &Path, directory: bool) -> Result<(), String> {
    let bad = || "Pocket TTS package path is not a trusted local file or directory.".to_owned();
    if !path.is_absolute() { return Err(bad()); }
    for part in path.components() {
        match part {
            Component::ParentDir | Component::CurDir => return Err(bad()),
            #[cfg(windows)]
            Component::Prefix(prefix) if !matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)) => return Err(bad()),
            #[cfg(windows)]
            Component::Normal(part) if part.to_string_lossy().contains(':') => return Err(bad()),
            _ => {}
        }
    }
    for ancestor in path.ancestors().filter(|x| !x.as_os_str().is_empty()) {
        let m = fs::symlink_metadata(ancestor).map_err(|_| bad())?;
        if m.file_type().is_symlink() { return Err(bad()); }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes() & 0x400 != 0 { return Err(bad()); }
        }
    }
    let m = fs::metadata(path).map_err(|_| bad())?;
    if if directory { !m.is_dir() } else { !m.is_file() } { return Err(bad()); }
    Ok(())
}
fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) { Err("Pocket TTS cancelled.".into()) } else { Ok(()) }
}
#[cfg(windows)]
fn normalize(text: &str) -> Result<String, String> {
    #[link(name = "normaliz")]
    unsafe extern "system" {
        fn NormalizeString(form: i32, src: *const u16, len: i32, dst: *mut u16, cap: i32) -> i32;
    }
    let src: Vec<u16> = text.encode_utf16().collect();
    if src.is_empty() || src.len() > 1600 { return Err("Invalid Pocket TTS text.".into()); }
    let mut dst = vec![0u16; src.len() * 4 + 8];
    // NormalizationC=1, Unicode NFC, Windows Normaliz.dll. Explicit count avoids nul-termination ambiguity.
    let len = unsafe { NormalizeString(1, src.as_ptr(), src.len() as i32, dst.as_mut_ptr(), dst.len() as i32) };
    if len <= 0 || len as usize > dst.len() { return Err("Could not normalize Pocket TTS text.".into()); }
    String::from_utf16(&dst[..len as usize]).map_err(|_| "Invalid Pocket TTS Unicode.".into())
}
#[cfg(not(windows))]
fn normalize(_text: &str) -> Result<String, String> {
    Err("Pocket TTS optional runtime has only been qualified on Windows.".into())
}
fn header(n: u32) -> [u8; 44] {
    let mut h = [0; 44];
    h[..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36+n).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes());
    h[22..24].copy_from_slice(&1u16.to_le_bytes());
    h[24..28].copy_from_slice(&RATE.to_le_bytes());
    h[28..32].copy_from_slice(&(RATE*2).to_le_bytes());
    h[32..34].copy_from_slice(&2u16.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&n.to_le_bytes());
    h
}
fn decode(mut input: impl Read, mut emit: impl FnMut(Vec<u8>) -> io::Result<()>) -> io::Result<()> {
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "Invalid Pocket TTS PCM stream");
    let mut h = [0; 44];
    input.read_exact(&mut h)?;
    // Official v4.0.1 binary writes zero; tagged source instead writes 1 billion frames.
    if h != header(0) && h != header(2_000_000_000) { return Err(bad()); }
    let mut b = [0; BLOCK]; let mut carry = 0usize; let mut total = 0usize;
    let mut tail=Vec::with_capacity(BLOCK+HOLD_BYTES);
    let wave=|pcm:&[u8]|{
        let mut wav=Vec::with_capacity(pcm.len()+44);
        wav.extend_from_slice(&header(pcm.len() as u32));wav.extend_from_slice(pcm);wav
    };
    loop {
        let n = match input.read(&mut b[carry..]) {
            Ok(n) => n, Err(e) if e.kind() == io::ErrorKind::Interrupted => continue, Err(e) => return Err(e),
        };
        if n == 0 { break; }
        let len = n + carry; let even = len & !1;
        if even != 0 {
            total += even;
            if total > LIMIT + WAV_HEADER_BYTES { return Err(bad()); }
            tail.extend_from_slice(&b[..even]);
            if tail.len()>HOLD_BYTES{
                let end=tail.len()-HOLD_BYTES;
                emit(wave(&tail[..end]))?;
                tail.drain(..end);
            }
        }
        carry = len - even;
        if carry != 0 { b[0] = b[even]; }
    }
    if carry != 0 || total == 0 { return Err(bad()); }
    if tail.len()>=WAV_HEADER_BYTES{
        let at=tail.len()-WAV_HEADER_BYTES;
        let footer=&tail[at..];
        if footer==header((total-WAV_HEADER_BYTES) as u32){
            // Exact canonical PCM format, exact real length; a footer is
            // metadata, not another audio packet. Remove before fade/output.
            tail.truncate(at);total-=WAV_HEADER_BYTES;
        }else if footer.starts_with(b"RIFF") && footer.get(8..16)==Some(b"WAVEfmt "){
            // Recognizable but malformed final header: fail closed rather
            // than send its bytes to the DAC.
            return Err(bad());
        }
    }
    if total==0||total>LIMIT||tail.is_empty(){return Err(bad());}
    // A non-zero last PCM sample followed by silence creates an impulse
    // (audible click). Ramp to zero in the retained tail without extending
    // the waveform or modifying the interior of a packet/utterance.
    let ramp_start=tail.len().saturating_sub(TAIL_BYTES);
    let frames=(tail.len()-ramp_start)/2;
    for (i,sample) in tail[ramp_start..].chunks_exact_mut(2).enumerate(){
        let value=i16::from_le_bytes([sample[0],sample[1]]) as i32;
        let numerator=(frames-1-i) as i32;
        let denominator=(frames.saturating_sub(1)).max(1) as i32;
        let scaled=(value*numerator/denominator) as i16;
        sample.copy_from_slice(&scaled.to_le_bytes());
    }
    emit(wave(&tail))?;
    Ok(())
}
struct ConfigGuard(PathBuf);
impl Drop for ConfigGuard { fn drop(&mut self) { let _ = fs::remove_file(&self.0); } }
struct ChildGuard(Child);
impl Drop for ChildGuard { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }
enum Output { Block(Vec<u8>), End(Result<(), String>) }

impl PocketTts {
    pub fn new(config: PocketTtsConfig) -> Result<Self, String> {
        checked(&config.executable, false)?;
        // The only executable accepted by this adapter is the exact official
        // Windows x64 runtime that passed native qualification.
        use sha2::{Digest,Sha256};
        let metadata=fs::metadata(&config.executable).map_err(|_|"Missing Pocket TTS runtime.")?;
        if metadata.len()>32*1024*1024{return Err("Invalid Pocket TTS runtime size.".into())}
        let mut executable=fs::File::open(&config.executable).map_err(|_|"Missing Pocket TTS runtime.")?;
        let mut hasher=Sha256::new();
        let mut bytes=[0u8;65536]; loop{let n=executable.read(&mut bytes).map_err(|_|"Could not verify Pocket TTS runtime.")?;if n==0{break}hasher.update(&bytes[..n]);}
        let actual=format!("{:x}",hasher.finalize());
        if actual!=RUNTIME_SHA{return Err("Pocket TTS runtime checksum mismatch.".into())}

        checked(&config.model_dir, true)?;
        checked(&config.cache, true)?;
        for (name,size) in [(MODEL,219_029_196),(TOKENIZER,246_586),(VOICE,4_130_608)] {
            let f = config.model_dir.join(name); checked(&f,false)?;
            if fs::metadata(&f).map_err(|_| "Missing Pocket TTS package file.")?.len()!=size {
                return Err("Pocket TTS package file size mismatch.".into());
            }
        }
        Ok(Self{config})
    }
    pub fn synthesize_stream(&self, text: &str, cancel: &AtomicBool, mut emit: impl FnMut(Vec<u8>) -> Result<(), String>) -> Result<(), String> {
        check_cancel(cancel)?;
        let spoken=crate::talk::normalize_spoken_text(text);let text=spoken.as_str();
        if text.trim().is_empty() || text.chars().count()>800 || text.chars().any(|c|c.is_control()) {
            return Err("Invalid Pocket TTS text.".into());
        }
        let text=normalize(text)?;
        // Cache directory is private application scratch; never overwrite existing files.
        let cfg=self.config.cache.join(format!("pocket-{}-{}.yaml",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
        let mut file=OpenOptions::new().write(true).create_new(true).open(&cfg).map_err(|_|"Could not create Pocket TTS config.")?;
        let _cfg=ConfigGuard(cfg.clone());
        file.write_all(CONFIG.as_bytes()).map_err(|_|"Could not write Pocket TTS config.")?;
        drop(file);
        let mut command=Command::new(&self.config.executable);
        command.arg("generate").arg("--text").arg("-").arg("--voice").arg(self.config.model_dir.join(VOICE))
            .arg("--output-path").arg("-").arg("--config").arg(cfg).arg("--quiet")
            .current_dir(&self.config.model_dir).env_clear()
            .env("HOME",&self.config.cache).env("USERPROFILE",&self.config.cache)
            .env("TMP",&self.config.cache).env("TEMP",&self.config.cache).env("TMPDIR",&self.config.cache)
            .env("HF_HUB_OFFLINE","1").env("TRANSFORMERS_OFFLINE","1")
            .env("RAYON_NUM_THREADS","4").env("FIRST_CHUNK_LENGTH_SECONDS","0")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)] {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
            if let Some(root)=std::env::var_os("SystemRoot") { let root=PathBuf::from(root); checked(&root,true)?; command.env("SystemRoot",root); }
        }
        let mut child=ChildGuard(crate::owned_worker::spawn(&mut command).map_err(|_|"Could not launch Pocket TTS.")?);
        let mut input=child.0.stdin.take().ok_or("Pocket TTS stdin unavailable.")?;
        let output=child.0.stdout.take().ok_or("Pocket TTS stdout unavailable.")?;
        let writer=thread::Builder::new().name("pocket-input".into()).spawn(move||input.write_all(text.as_bytes()))
            .map_err(|_|"Could not start Pocket TTS input.")?;
        let (tx,rx)=mpsc::sync_channel(8);
        let reader=thread::Builder::new().name("pocket-output".into()).spawn(move||{
            let end=decode(output, |wav|tx.send(Output::Block(wav)).map_err(|_|io::Error::new(io::ErrorKind::BrokenPipe,"receiver closed")));
            let _=tx.send(Output::End(end.map_err(|_|"Invalid Pocket TTS audio stream.".into())));
        }).map_err(|_|"Could not start Pocket TTS output.")?;
        let deadline=Instant::now()+TIMEOUT;
        let result=(||->Result<(),String>{
            loop {
                check_cancel(cancel)?;
                if Instant::now()>=deadline {return Err("Pocket TTS timed out.".into());}
                match rx.recv_timeout(Duration::from_millis(25)) {
                    Ok(Output::Block(wav))=>{check_cancel(cancel)?;emit(wav)?;},
                    Ok(Output::End(result))=>{result?;break;},
                    Err(mpsc::RecvTimeoutError::Timeout)=>{},
                    Err(mpsc::RecvTimeoutError::Disconnected)=>return Err("Pocket TTS output disconnected.".into()),
                }
            }
            loop {
                check_cancel(cancel)?;
                if Instant::now()>=deadline {return Err("Pocket TTS exit timed out.".into());}
                if let Some(status)=child.0.try_wait().map_err(|_|"Could not check Pocket TTS exit.")? {
                    if !status.success(){return Err("Pocket TTS generation failed.".into());}
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Ok(())
        })();
        // Drop bounded receiver first; any blocked producer wakes, then kill and reap child.
        drop(rx);drop(child);
        if reader.is_finished(){let _=reader.join();}
        if writer.is_finished(){let _=writer.join();}
        result
    }
    pub fn synthesize(&self,text:&str,cancel:&AtomicBool)->Result<Vec<u8>,String> {
        let mut pcm=Vec::new();
        self.synthesize_stream(text,cancel,|wav|{pcm.extend_from_slice(&wav[44..]);Ok(())})?;
        let mut wav=header(pcm.len() as u32).to_vec();wav.append(&mut pcm);Ok(wav)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn exact_header_modes_and_byte_conservation(){
        for n in [0,2_000_000_000]{
            let src=[header(n).as_slice(),&[1,2,3,4]].concat();let mut result=Vec::new();
            decode(&src[..],|wav|{assert_eq!(wav[..44],header(4));result.extend_from_slice(&wav[44..]);Ok(())}).unwrap();
            assert_eq!(result,&[1,2,0,0]);
        }
    }
    #[test] fn only_utterance_tail_fades_to_zero_preserving_duration_and_interior(){
        struct ShortReads<'a>(&'a [u8]);
        impl Read for ShortReads<'_>{
            fn read(&mut self,out:&mut [u8])->io::Result<usize>{
                let n=out.len().min(self.0.len()).min(117);
                out[..n].copy_from_slice(&self.0[..n]);self.0=&self.0[n..];Ok(n)
            }
        }
        let frames=RATE as usize/4;
        let pcm:Vec<_>=(0..frames).flat_map(|_|12_000i16.to_le_bytes()).collect();
        let data=[header(0).as_slice(),pcm.as_slice()].concat();
        let mut output=Vec::new();let mut packets=0;
        decode(ShortReads(&data),|wav|{
            assert_eq!(wav[..44],header((wav.len()-44) as u32));
            output.extend_from_slice(&wav[44..]);packets+=1;Ok(())
        }).unwrap();
        assert!(packets>1);assert_eq!(output.len(),pcm.len());
        let ramp=output.len()-TAIL_BYTES;
        assert_eq!(&output[..ramp],&pcm[..ramp]);
        let values:Vec<_>=output[ramp..].chunks_exact(2).map(|p|i16::from_le_bytes([p[0],p[1]])).collect();
        assert_eq!(values.first(),Some(&12000));assert_eq!(values.last(),Some(&0));
        assert!(values.windows(2).all(|pair|pair[0]>=pair[1]));
        assert!(values.windows(2).all(|pair|pair[0]-pair[1]<100));
    }
    #[test] fn strips_exact_official_final_wav_metadata_from_silent_tail(){
        // Reproduces an actual official Windows stdout fixture: speech,
        // hundreds of milliseconds of silence, then the corrected RIFF
        // header on stdout. Playing those ASCII bytes produced a loud click.
        let mut pcm=vec![0u8;128640];
        pcm[..2000].chunks_exact_mut(2).for_each(|p|p.copy_from_slice(&1234i16.to_le_bytes()));
        let data=[header(0).as_slice(),pcm.as_slice(),header(pcm.len() as u32).as_slice()].concat();
        let mut output=Vec::new();
        decode(&data[..],|wav|{output.extend_from_slice(&wav[44..]);Ok(())}).unwrap();
        assert_eq!(output,pcm);
        assert!(output[output.len()-TAIL_BYTES..].iter().all(|&b|b==0));
    }
    #[test] fn malformed_final_header_is_not_played(){
        let pcm=vec![0u8;1920];
        let data=[header(0).as_slice(),pcm.as_slice(),header(1918).as_slice()].concat();
        let mut output=Vec::new();
        assert!(decode(&data[..],|wav|{output.extend_from_slice(&wav[44..]);Ok(())}).is_err());
        assert!(output.iter().all(|&b|b==0));
    }
    #[test] fn rejects_invalid_and_odd(){
        for n in [4,17] {assert!(decode(&header(n)[..],|_|Ok(())).is_err());}
        let src=[header(0).as_slice(),&[1,2,3]].concat();
        assert!(decode(&src[..],|_|Ok(())).is_err());
    }
    #[cfg(windows)]
    #[test] fn nfc(){assert_eq!(normalize("c\u{0069}elo e\u{0300}").unwrap(),"cielo è");}
}

