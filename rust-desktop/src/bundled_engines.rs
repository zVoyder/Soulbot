//! Locate Windows x64 process resources from the trusted Tauri resource directory.
//! Model files, PATH, the working directory, and webview settings are not inputs.
use std::fmt;
use std::fs::{self, File, Metadata};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

const MAX_ENGINE_ITEMS: usize = 8_192;
const MAX_TREE_DEPTH: usize = 12;
const DOS_HEADER_SIZE: usize = 64;
const MAX_PE_OFFSET: u32 = 1 << 20;
const PE_AMD64: u16 = 0x8664;
const PE32_PLUS: u16 = 0x020b;

#[derive(Debug, PartialEq, Eq)]
pub struct EnginePaths {
    pub whisper: PathBuf,
    pub llama: PathBuf,
    pub llama_accelerated: Option<PathBuf>,
    pub llama_asr: Option<PathBuf>,
    pub llama_asr_accelerated: Option<PathBuf>,
    pub native_tts:Option<PathBuf>,
    pub native_tts_accelerated:Option<PathBuf>,
    pub piper: PathBuf,
    pub linnet: Option<PathBuf>,
    pub pocket: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum LayoutError {
    ResourceRoot,
    Missing(&'static str),
    Unsafe(&'static str),
    InvalidImage(&'static str),
}

impl fmt::Display for LayoutError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ResourceRoot => out.write_str("The installed Soulbot resource directory is unavailable or unsafe."),
            Self::Missing(name) => write!(out, "A required bundled {name} resource is missing. Repair the Soulbot installation."),
            Self::Unsafe(name) => write!(out, "Bundled {name} resources are not in the expected local layout. Repair the Soulbot installation."),
            Self::InvalidImage(name) => write!(out, "A bundled {name} binary is not a Windows x64 image. Repair the Soulbot installation."),
        }
    }
}

impl std::error::Error for LayoutError {}

impl EnginePaths {
    pub fn from_resources(resource_dir: &Path) -> Result<Self, LayoutError> {
        if !local_absolute(resource_dir)
            || resource_dir.components().any(|part| matches!(part, Component::ParentDir | Component::CurDir))
        {
            return Err(LayoutError::ResourceRoot);
        }
        // Reject links/junctions anywhere in the resource path rather than silently
        // accepting a resource directory re-mapped to another writable location.
        for ancestor in resource_dir.ancestors().filter(|path| path.file_name().is_some()) {
            let metadata = fs::symlink_metadata(ancestor).map_err(|_| LayoutError::ResourceRoot)?;
            if redirected(&metadata) || !metadata.is_dir() {
                return Err(LayoutError::ResourceRoot);
            }
        }
        let root = resource_dir.canonicalize().map_err(|_| LayoutError::ResourceRoot)?;
        if !local_absolute(&root) || !root.is_dir() {
            return Err(LayoutError::ResourceRoot);
        }
        let engines = root.join("engines");
        directory(&engines, "engine")?;

        let whisper = engine(&engines, "whisper", "whisper-cli.exe", "Whisper")?;
        let llama = engine(&engines, "llama", "llama-server.exe", "llama-server")?;
        let piper = engine(&engines, "piper", "piper_exe.exe", "Piper")?;
        let bin = piper.parent().expect("fixed Piper parent");
        for dll in ["piper.dll", "onnxruntime.dll", "onnxruntime_providers_shared.dll"] {
            image(&bin.join(dll), "Piper", true)?;
        }
        let phonemes = bin.join("espeak-ng-data");
        directory(&phonemes, "Piper phoneme data")?;
        file(&phonemes.join("phondata"), "Piper phoneme data")?;

        // Optional isolated official Vulkan asset. A missing or malformed
        // acceleration tree must never block the known CPU engine.
        let llama_accelerated=engine(&engines,"llama-vulkan","llama-server.exe","llama-server Vulkan").ok();
        // ASR language prefill is fixed in b13638. Keep this runtime isolated
        // from the already-qualified conversation and cloned voice engines.
        let llama_asr=engine(&engines,"llama-asr","llama-server.exe","Qwen ASR CPU").ok();
        let llama_asr_accelerated=if llama_asr.is_some(){engine(&engines,"llama-asr-vulkan","llama-server.exe","Qwen ASR Vulkan").ok()}else{None};
        let native_tts=engine(&engines,"qwentts","soulbot-qwentts-sidecar.exe","Native Qwen speech").ok();
        // Keep native CPU and Vulkan dependencies isolated: an absent Vulkan
        // loader must not make the CPU-only DLL tree unloadable.
        let native_tts_accelerated=engine(&engines,"qwentts-vulkan","soulbot-qwentts-sidecar.exe","Native Qwen speech Vulkan").ok();
        let linnet=standalone_engine(&engines,"linnet","soulbot-linnet.exe","Linnet speech").ok();
        let pocket=standalone_engine(&engines,"pocket-tts","pocket-tts.exe","Pocket TTS").ok();
        Ok(Self { whisper, llama, llama_accelerated, llama_asr,llama_asr_accelerated, native_tts,native_tts_accelerated,piper,linnet,pocket })
    }
}

fn local_absolute(path: &Path) -> bool {
    if !path.is_absolute() { return false; }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        matches!(path.components().next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    }
    #[cfg(not(windows))]
    { true }
}

fn redirected(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() { return true; }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    { false }
}

fn entry(path: &Path, label: &'static str) -> Result<Metadata, LayoutError> {
    let metadata = fs::symlink_metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound { LayoutError::Missing(label) }
        else { LayoutError::Unsafe(label) }
    })?;
    if redirected(&metadata) { return Err(LayoutError::Unsafe(label)); }
    Ok(metadata)
}

fn directory(path: &Path, label: &'static str) -> Result<(), LayoutError> {
    if !entry(path, label)?.is_dir() { return Err(LayoutError::Unsafe(label)); }
    Ok(())
}

fn file(path: &Path, label: &'static str) -> Result<(), LayoutError> {
    let metadata = entry(path, label)?;
    if !metadata.is_file() || metadata.len() == 0 { return Err(LayoutError::Unsafe(label)); }
    Ok(())
}

fn image(path: &Path, label: &'static str, expect_dll: bool) -> Result<(), LayoutError> {
    file(path, label)?;
    let bad = |_| LayoutError::InvalidImage(label);
    let mut file = File::open(path).map_err(bad)?;
    let mut dos = [0; DOS_HEADER_SIZE];
    file.read_exact(&mut dos).map_err(bad)?;
    let offset = u32::from_le_bytes(dos[0x3c..0x40].try_into().unwrap());
    if !dos.starts_with(b"MZ") || !(DOS_HEADER_SIZE as u32..=MAX_PE_OFFSET).contains(&offset) {
        return Err(LayoutError::InvalidImage(label));
    }
    file.seek(SeekFrom::Start(u64::from(offset))).map_err(bad)?;
    let mut pe = [0; 26];
    file.read_exact(&mut pe).map_err(bad)?;
    let u16_at = |index| u16::from_le_bytes(pe[index..index + 2].try_into().unwrap());
    let characteristics = u16_at(22);
    if !pe.starts_with(b"PE\0\0") || u16_at(4) != PE_AMD64 || u16_at(20) < 112
        || u16_at(24) != PE32_PLUS || characteristics & 0x0002 == 0
        || (characteristics & 0x2000 != 0) != expect_dll
    {
        return Err(LayoutError::InvalidImage(label));
    }
    Ok(())
}

fn engine(
    root: &Path, subdir: &str, executable: &str, label: &'static str,
) -> Result<PathBuf, LayoutError> {
    let dir = root.join(subdir);
    directory(&dir, label)?;
    let path = dir.join(executable);
    image(&path, label, false)?;
    let mut items = 0;
    let mut sibling_dll = false;
    inspect_tree(&dir, label, 0, &mut items, &mut sibling_dll)?;
    if !sibling_dll { return Err(LayoutError::Missing(label)); }
    let canonical = path.canonicalize().map_err(|_| LayoutError::Unsafe(label))?;
    if !local_absolute(&canonical) || canonical != path { return Err(LayoutError::Unsafe(label)); }
    Ok(canonical)
}

fn standalone_engine(root:&Path,subdir:&str,executable:&str,label:&'static str)->Result<PathBuf,LayoutError>{
    let dir=root.join(subdir);directory(&dir,label)?;
    let path=dir.join(executable);image(&path,label,false)?;
    file(&dir.join("LICENSE"),label)?;file(&dir.join("NOTICE"),label)?;
    let mut items=0;let mut sibling_dll=false;
    inspect_tree(&dir,label,0,&mut items,&mut sibling_dll)?;
    let canonical=path.canonicalize().map_err(|_|LayoutError::Unsafe(label))?;
    if !local_absolute(&canonical)||canonical!=path{return Err(LayoutError::Unsafe(label))}
    Ok(canonical)
}
fn inspect_tree(
    dir: &Path, label: &'static str, depth: usize, seen: &mut usize, sibling_dll: &mut bool,
) -> Result<(), LayoutError> {
    if depth > MAX_TREE_DEPTH { return Err(LayoutError::Unsafe(label)); }
    for item in fs::read_dir(dir).map_err(|_| LayoutError::Unsafe(label))? {
        *seen += 1;
        if *seen > MAX_ENGINE_ITEMS { return Err(LayoutError::Unsafe(label)); }
        let path = item.map_err(|_| LayoutError::Unsafe(label))?.path();
        let metadata = entry(&path, label)?;
        if metadata.is_dir() {
            inspect_tree(&path, label, depth + 1, seen, sibling_dll)?;
        } else if metadata.is_file() {
            if path.extension().and_then(|part| part.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("dll")) {
                image(&path, label, true)?;
                if depth == 0 { *sibling_dll = true; }
            }
        } else {
            return Err(LayoutError::Unsafe(label));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "soulbot-resources-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }
        fn put(&self, path: &str, data: &[u8]) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, data).unwrap();
        }
        fn complete(&self) {
            for (slug, exe) in [
                ("whisper", "whisper-cli.exe"), ("llama", "llama-server.exe"), ("piper", "piper_exe.exe")
            ] {
                self.put(&format!("engines/{slug}/{exe}"), &fixture_image(false));
            }
            for (slug, dll) in [
                ("whisper", "whisper.dll"), ("llama", "llama.dll"),
                ("piper", "piper.dll"), ("piper", "onnxruntime.dll"),
                ("piper", "onnxruntime_providers_shared.dll"),
            ] {
                self.put(&format!("engines/{slug}/{dll}"), &fixture_image(true));
            }
            self.put("engines/piper/espeak-ng-data/phondata", b"fixture");
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    fn fixture_image(dll: bool) -> Vec<u8> {
        // Only a fabricated PE header for shape testing; this is never run.
        let mut bytes = vec![0; 320];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
        bytes[64..68].copy_from_slice(b"PE\0\0");
        bytes[68..70].copy_from_slice(&PE_AMD64.to_le_bytes());
        bytes[84..86].copy_from_slice(&240u16.to_le_bytes());
        bytes[86..88].copy_from_slice(&(if dll { 0x2002u16 } else { 0x0002u16 }).to_le_bytes());
        bytes[88..90].copy_from_slice(&PE32_PLUS.to_le_bytes());
        bytes
    }

    #[test]
    fn resolves_only_exact_local_layout_and_no_env() {
        let f = Fixture::new();
        f.complete();
        f.put("engines/whisper/tools/whisper-cli.exe", b"not used");
        let paths = EnginePaths::from_resources(&f.0).unwrap();
        assert_eq!(paths.whisper, f.0.join("engines/whisper/whisper-cli.exe"));
        assert_eq!(paths.llama, f.0.join("engines/llama/llama-server.exe"));
        assert_eq!(paths.piper, f.0.join("engines/piper/piper_exe.exe"));
    }

    #[test]
    fn dedicated_asr_runtime_is_isolated_and_requires_cpu_fallback(){
        let f=Fixture::new();f.complete();
        f.put("engines/llama-asr-vulkan/llama-server.exe",&fixture_image(false));
        f.put("engines/llama-asr-vulkan/llama.dll",&fixture_image(true));
        assert!(EnginePaths::from_resources(&f.0).unwrap().llama_asr_accelerated.is_none());
        f.put("engines/llama-asr/llama-server.exe",&fixture_image(false));
        f.put("engines/llama-asr/llama.dll",&fixture_image(true));
        let both=EnginePaths::from_resources(&f.0).unwrap();
        assert_ne!(both.llama_asr.as_ref(),Some(&both.llama));
        assert_ne!(both.llama_asr,both.llama_asr_accelerated);
        f.put("engines/llama-asr-vulkan/llama.dll",b"broken");
        assert!(EnginePaths::from_resources(&f.0).unwrap().llama_asr_accelerated.is_none());
    }

    #[test]
    fn optional_native_gpu_tree_never_breaks_cpu_tree(){
        let f=Fixture::new();f.complete();
        f.put("engines/qwentts/soulbot-qwentts-sidecar.exe",&fixture_image(false));
        f.put("engines/qwentts/qwen.dll",&fixture_image(true));
        let cpu=EnginePaths::from_resources(&f.0).unwrap();
        assert!(cpu.native_tts.is_some());assert!(cpu.native_tts_accelerated.is_none());
        f.put("engines/qwentts-vulkan/soulbot-qwentts-sidecar.exe",&fixture_image(false));
        f.put("engines/qwentts-vulkan/qwen.dll",&fixture_image(true));
        let both=EnginePaths::from_resources(&f.0).unwrap();
        assert_ne!(both.native_tts,both.native_tts_accelerated);
        f.put("engines/qwentts-vulkan/qwen.dll",b"broken");
        let fallback=EnginePaths::from_resources(&f.0).unwrap();
        assert!(fallback.native_tts.is_some());assert!(fallback.native_tts_accelerated.is_none());
    }
    #[test]
    fn optional_linnet_standalone_requires_notices_and_valid_image(){
        let f=Fixture::new();f.complete();
        f.put("engines/linnet/soulbot-linnet.exe",&fixture_image(false));
        assert!(EnginePaths::from_resources(&f.0).unwrap().linnet.is_none());
        f.put("engines/linnet/LICENSE",b"license");f.put("engines/linnet/NOTICE",b"notice");
        assert!(EnginePaths::from_resources(&f.0).unwrap().linnet.is_some());
        f.put("engines/linnet/soulbot-linnet.exe",b"invalid");
        assert!(EnginePaths::from_resources(&f.0).unwrap().linnet.is_none());
    }
    #[test]
    fn fails_closed_for_missing_fixed_executable_sibling_or_data() {
        let f = Fixture::new();
        assert_eq!(EnginePaths::from_resources(&f.0), Err(LayoutError::Missing("engine")));
        f.complete();
        fs::remove_file(f.0.join("engines/whisper/whisper-cli.exe")).unwrap();
        f.put("engines/whisper/tools/whisper-cli.exe", &fixture_image(false));
        assert_eq!(EnginePaths::from_resources(&f.0), Err(LayoutError::Missing("Whisper")));
        f.complete();
        fs::remove_file(f.0.join("engines/llama/llama.dll")).unwrap();
        assert_eq!(EnginePaths::from_resources(&f.0), Err(LayoutError::Missing("llama-server")));
        f.complete();
        fs::remove_file(f.0.join("engines/piper/espeak-ng-data/phondata")).unwrap();
        assert_eq!(EnginePaths::from_resources(&f.0), Err(LayoutError::Missing("Piper phoneme data")));
    }

    #[test]
    fn rejects_wrong_cpu_invalid_headers_and_dlls_in_place_of_executable() {
        let f = Fixture::new(); f.complete();
        let mut arm64 = fixture_image(false);
        arm64[68..70].copy_from_slice(&0xaa64u16.to_le_bytes());
        f.put("engines/whisper/whisper-cli.exe", &arm64);
        assert_eq!(EnginePaths::from_resources(&f.0), Err(LayoutError::InvalidImage("Whisper")));
        f.complete();
        f.put("engines/piper/piper_exe.exe", &fixture_image(true));
        assert_eq!(EnginePaths::from_resources(&f.0), Err(LayoutError::InvalidImage("Piper")));
        f.complete();
        f.put("engines/llama/llama.dll", b"MZ");
        assert_eq!(EnginePaths::from_resources(&f.0), Err(LayoutError::InvalidImage("llama-server")));
    }

    #[test]
    fn rejects_relative_parent_traversal_and_executable_directory() {
        let f = Fixture::new(); f.complete();
        assert_eq!(EnginePaths::from_resources(Path::new("engines")), Err(LayoutError::ResourceRoot));
        // PathBuf::join normalizes parent traversal on verbatim Windows paths.
        // Construct the literal path to exercise the guard, not path normalization.
        let mut raw = f.0.as_os_str().to_os_string();
        #[cfg(windows)]
        raw.push("\\engines\\..");
        #[cfg(not(windows))]
        raw.push("/engines/..");
        let traversal = PathBuf::from(raw);
        assert!(traversal.components().any(|c| matches!(c, Component::ParentDir)), "fixture must retain literal traversal");
        assert_eq!(EnginePaths::from_resources(&traversal), Err(LayoutError::ResourceRoot));
        let bin = f.0.join("engines/llama/llama-server.exe");
        fs::remove_file(&bin).unwrap();
        fs::create_dir(bin).unwrap();
        assert_eq!(EnginePaths::from_resources(&f.0), Err(LayoutError::Unsafe("llama-server")));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_linked_root_binary_engine_folder_and_dependency() {
        use std::os::unix::fs::symlink;
        let f = Fixture::new(); f.complete();
        let other = Fixture::new(); other.complete();
        let root_link = f.0.join("resource-alias");
        symlink(&other.0, &root_link).unwrap();
        assert_eq!(EnginePaths::from_resources(&root_link), Err(LayoutError::ResourceRoot));
        let binary = f.0.join("engines/llama/llama-server.exe");
        fs::remove_file(&binary).unwrap();
        symlink(other.0.join("engines/llama/llama-server.exe"), &binary).unwrap();
        assert_eq!(EnginePaths::from_resources(&f.0), Err(LayoutError::Unsafe("llama-server")));
        fs::remove_file(binary).unwrap();
        f.complete();
        symlink(other.0.join("engines/llama/llama.dll"), f.0.join("engines/piper/replacement.dll")).unwrap();
        assert_eq!(EnginePaths::from_resources(&f.0), Err(LayoutError::Unsafe("Piper")));
        let dir = f.0.join("engines/whisper");
        fs::remove_dir_all(&dir).unwrap();
        symlink(other.0.join("engines/whisper"), &dir).unwrap();
        assert_eq!(EnginePaths::from_resources(&f.0), Err(LayoutError::Unsafe("Whisper")));
    }
}
