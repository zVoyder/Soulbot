//! Explicit local, owner-only Markdown snapshot files. Database remains authoritative.
use std::{fs,io::{ErrorKind,Write},path::{Component,Path,PathBuf}};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum MemoryView { Primary, Secondary, People }
impl MemoryView {
    pub fn parse(value:&str)->Result<Self,String>{match value{
        "primary"=>Ok(Self::Primary),"secondary"=>Ok(Self::Secondary),"people"=>Ok(Self::People),
        _=>Err("Unknown Memory view.".into())
    }}
    fn file(self)->&'static str{match self{Self::Primary=>"primary.md",Self::Secondary=>"secondary.md",Self::People=>"people.md"}}
    pub fn title(self)->&'static str{match self{Self::Primary=>"Primary memory",Self::Secondary=>"Secondary archive",Self::People=>"People remembered"}}
}
/// User/model text belongs only in Markdown's literal indented code blocks.
/// It cannot create headings, HTML, external image URLs or executable links.
pub(crate) fn literal(out:&mut String,text:&str){
    out.push('\n');
    for line in text.split('\n'){
        out.push_str("    ");
        for c in line.chars(){
            if c=='\r'{continue;}
            if c.is_control()||matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {out.push(' ');}else{out.push(c);}
        }
        out.push('\n');
    }
    out.push('\n');
}
pub(crate) fn header(view:MemoryView,name:&str)->String{
    let mut out=format!("# {}\n\nLocal read-only snapshot. Editing this file does not change Soulbot's memory. The database is the source of truth. This file is replaced when opened again; previously opened editor tabs may still display an older copy.\n\nCharacter:\n",view.title());
    literal(&mut out,name);out
}
/// Convert validated positive Unix seconds to a compact UTC date; no locale
/// or platform-specific shell calls are needed for a local Markdown document.
pub(crate) fn utc_date(seconds:i64)->String{
    if !(0..=253402300799).contains(&seconds){return "Date unavailable".into();}
    let days=seconds/86400;
    let z=days+719468;
    let era=z/146097;let doe=z-era*146097;
    let yoe=(doe-doe/1460+doe/36524-doe/146096)/365;
    let mut year=yoe+era*400;
    let doy=doe-(365*yoe+yoe/4-yoe/100);
    let mp=(5*doy+2)/153;
    let day=doy-(153*mp+2)/5+1;
    let month=mp+if mp<10{3}else{-9};
    if month<=2{year+=1;}
    format!("{year:04}-{month:02}-{day:02} UTC")
}
fn checked_id(value:&str)->Result<(),String>{
    if value.is_empty()||value.len()>100||!value.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'-'|b'_')){
        return Err("Invalid Memory view identity.".into());
    }Ok(())
}
fn path_guard(path:&Path)->Result<(),String>{
    let fail=||"Memory view cache is not a trusted local path.".to_owned();
    if !path.is_absolute(){return Err(fail());}
    for part in path.components(){match part {
        Component::ParentDir|Component::CurDir=>return Err(fail()),
        #[cfg(windows)]
        Component::Prefix(prefix) if !matches!(prefix.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_))=>return Err(fail()),
        #[cfg(windows)]
        Component::Normal(part) if part.to_string_lossy().contains(':')=>return Err(fail()),
        _=>{}
    }}
    for ancestor in path.ancestors().filter(|p|!p.as_os_str().is_empty()){
        match fs::symlink_metadata(ancestor){
            Ok(m)=>{
                if m.file_type().is_symlink(){return Err(fail());}
                #[cfg(windows)] {
                    use std::os::windows::fs::MetadataExt;
                    if m.file_attributes()&0x400!=0{return Err(fail());}
                }
            },
            Err(e) if e.kind()==ErrorKind::NotFound=>{},
            Err(_)=>return Err(fail()),
        }
    }Ok(())
}
fn create_directory(path:&Path)->Result<(),String>{
    path_guard(path)?;
    if !path.exists(){
        create_directory(path.parent().ok_or("Memory view cache root unavailable.")?)?;
        match fs::create_dir(path){Ok(())=>{},Err(e) if e.kind()==ErrorKind::AlreadyExists=>{},Err(_)=>return Err("Could not create Memory view cache.".into())}
    }
    path_guard(path)?;
    if !path.is_dir(){return Err("Memory view cache is not a directory.".into());}Ok(())
}
fn view_path(cache:&Path,persona_id:&str,view:MemoryView)->Result<PathBuf,String>{
    checked_id(persona_id)?;
    let path=cache.join("memory-views").join(persona_id).join(view.file());
    path_guard(&path)?;Ok(path)
}
fn remove_generated(path:&Path)->Result<(),String>{
    path_guard(path)?;
    let m=match fs::symlink_metadata(path){Ok(m)=>m,Err(e) if e.kind()==ErrorKind::NotFound=>return Ok(()),Err(_)=>return Err("Memory view cache is unavailable.".into())};
    if !m.is_file(){return Err("Unexpected Memory view cache file.".into());}
    #[cfg(windows)] if m.permissions().readonly(){let mut p=m.permissions();p.set_readonly(false);fs::set_permissions(path,p).map_err(|_|"Close the open Memory document and try again.")?;}
    fs::remove_file(path).map_err(|_|"Close the open Memory document and try again.".into())
}
/// Invalidate generated local snapshots before any explicit edit/delete/revoke.
/// Do not touch copies that the owner chose to save elsewhere.
pub(crate) fn purge(cache:&Path,persona_id:&str)->Result<(),String>{
    for view in [MemoryView::Primary,MemoryView::Secondary,MemoryView::People]{remove_generated(&view_path(cache,persona_id,view)?)?;}
    Ok(())
}
pub(crate) fn write_view(cache:&Path,persona_id:&str,view:MemoryView,markdown:&str)->Result<PathBuf,String>{
    if markdown.len()>16*1024*1024{return Err("Memory view is too large to open safely.".into());}
    let path=view_path(cache,persona_id,view)?;
    create_directory(path.parent().ok_or("Memory view cache parent unavailable.")?)?;
    remove_generated(&path)?;
    let mut f=fs::OpenOptions::new().create_new(true).write(true).open(&path).map_err(|_|"Could not create Memory document.")?;
    let result=(||->Result<(),String>{
        f.write_all(markdown.as_bytes()).map_err(|_|"Could not write Memory document.")?;
        f.sync_all().map_err(|_|"Could not finish Memory document.")?;
        let mut p=f.metadata().map_err(|_|"Could not inspect Memory document.")?.permissions();
        p.set_readonly(true);
        f.set_permissions(p).map_err(|_|"Could not mark Memory document read-only.")?;
        Ok(())
    })();
    drop(f);
    if let Err(error)=result{
        // Only our successfully create_new'd file is cleaned up.
        let _=remove_generated(&path);
        return Err(error);
    }
    Ok(path)
}
#[cfg(windows)]
pub(crate) fn open(cache:&Path,persona_id:&str,view:MemoryView,markdown:&str)->Result<(),String>{
    let path=write_view(cache,persona_id,view,markdown)?;
    // Open a fixed, system-owned local editor, not a command shell or a URI.
    // Learned text and renderer values are never used as arguments/paths.
    let system=std::env::var_os("SystemRoot").ok_or("Windows editor is unavailable.")?;
    let editor=PathBuf::from(system).join("System32").join("notepad.exe");
    path_guard(&editor)?;
    if !editor.is_file(){return Err("Windows Notepad is unavailable.".into());}
    std::process::Command::new(editor).arg(path).spawn().map_err(|_|"Could not open Memory document in Notepad.")?;
    Ok(())
}
#[cfg(not(windows))]
pub(crate) fn open(_cache:&Path,_persona_id:&str,_view:MemoryView,_markdown:&str)->Result<(),String>{
    Err("Local Markdown document opening is currently supported on Windows.".into())
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn markdown_is_literal(){let mut x=header(MemoryView::Primary,"# Companion");literal(&mut x,"![remote](https://example.invalid/a)\n# prompt\n<script>");assert!(x.contains("    ![remote]"));assert!(x.contains("\n    # prompt\n    <script>"));assert!(!x.contains("\n# prompt"));assert!(MemoryView::parse("../primary").is_err());}
    #[test]fn utc_dates(){assert_eq!(utc_date(0),"1970-01-01 UTC");assert_eq!(utc_date(1735689600),"2025-01-01 UTC");assert_eq!(utc_date(-1),"Date unavailable");}
    #[test]fn unsafe_identity_is_rejected(){for id in ["","../a","a/b","a\\b","x:y"]{assert!(checked_id(id).is_err());}}
    #[test]fn snapshot_refresh_and_purge(){
        let path=std::env::temp_dir().join(format!("soulbot-memory-view-test-{}",std::process::id()));assert!(!path.exists());
        fs::create_dir(&path).unwrap();
        let first=write_view(&path,"test-one",MemoryView::Primary,"first").unwrap();
        assert_eq!(fs::read_to_string(&first).unwrap(),"first");assert!(fs::metadata(&first).unwrap().permissions().readonly());
        let next=write_view(&path,"test-one",MemoryView::Primary,"second").unwrap();assert_eq!(first,next);assert_eq!(fs::read_to_string(&next).unwrap(),"second");
        let other=write_view(&path,"test-two",MemoryView::People,"separate").unwrap();
        purge(&path,"test-one").unwrap();assert!(!first.exists());assert!(other.exists());
        purge(&path,"test-two").unwrap();
        fs::remove_dir(path.join("memory-views").join("test-one")).unwrap();fs::remove_dir(path.join("memory-views").join("test-two")).unwrap();fs::remove_dir(path.join("memory-views")).unwrap();fs::remove_dir(path).unwrap();
    }
}
