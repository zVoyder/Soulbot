use base64::{Engine as _, engine::general_purpose};
use image::{ImageFormat, ImageReader, Limits};
use serde::{Deserialize, Serialize};
use std::fs;
use std::collections::HashSet;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

const MAX_PROFILES:usize=96;
const MAX_STORE_BYTES:u64=32*1024*1024;
const MAX_AVATAR_BYTES:usize=3*1024*1024;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all="camelCase", deny_unknown_fields)]
pub struct ProfileDraft {
    pub prefer_reference_detail:bool,
    pub id:Option<String>,
    pub name:String,
    pub family_name:Option<String>,
    pub display_name:Option<String>,
    pub soul:String,
    pub model_id:Option<String>,
    pub stt_id:Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub language:Option<String>,
    pub voice_id:Option<String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all="camelCase")]
pub struct Profile {
    #[serde(default)]
    pub prefer_reference_detail:bool,
    pub id:String,
    pub name:String,
    pub family_name:Option<String>,
    pub display_name:Option<String>,
    pub soul:String,
    pub model_id:Option<String>,
    #[serde(default)]
    pub stt_id:Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub language:Option<String>,
    pub voice_id:Option<String>,
    pub avatar_data_url:Option<String>,
}
impl Profile {
    pub fn name_for_talk(&self) -> String {
        self.display_name.clone().unwrap_or_else(||match &self.family_name {
            Some(family)=>format!("{} {}",self.name,family),None=>self.name.clone()
        })
    }
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all="camelCase", default)]
pub struct ProfileSnapshot { pub active_id:Option<String>, pub items:Vec<Profile>, pub starter_seeded:bool }
/// Portable data only. The file never includes internal IDs, credentials,
/// platform account identities, transcripts, model weights or third-party notes.
#[derive(Clone,Debug,Deserialize,Serialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct PortableNote {pub label:String,pub summary:String}
/// Only the local owner's reviewed aliases and structured facts are portable.
/// There are deliberately no account IDs, transcripts, source/confidence
/// assertions, biometric fields, or platform consent in this representation.
#[derive(Clone,Copy,Debug,Deserialize,Serialize,PartialEq,Eq,Hash)]
#[serde(rename_all="camelCase")]
pub enum PortableAliasKind {PreferredName,Nickname,DisplayName}
#[derive(Clone,Copy,Debug,Deserialize,Serialize,PartialEq,Eq,Hash)]
#[serde(rename_all="camelCase")]
pub enum PortableFactKind {Preference,Project,CommunicationStyle,OtherReviewed}
#[derive(Clone,Debug,Deserialize,Serialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct PortableOwnerAlias {pub kind:PortableAliasKind,pub value:String}
#[derive(Clone,Debug,Deserialize,Serialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct PortableOwnerFact {pub kind:PortableFactKind,pub label:String,pub summary:String}
#[derive(Clone,Debug,Default,Deserialize,Serialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct PortableOwnerMemory {pub aliases:Vec<PortableOwnerAlias>,pub facts:Vec<PortableOwnerFact>}
impl PortableOwnerMemory {
    pub fn is_empty(&self)->bool{self.aliases.is_empty()&&self.facts.is_empty()}
    pub fn validate(&self)->Result<(),String>{
        fn text(value:&str,max:usize)->bool{
            !value.is_empty()&&value.len()<=max&&value.trim()==value&&
                !value.chars().any(|c|c.is_control()||matches!(c,'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        }
        let mut aliases=HashSet::new();
        let mut facts=HashSet::new();
        if self.aliases.len()>16||self.facts.len()>64||
            self.aliases.iter().any(|a|!text(&a.value,160)||!aliases.insert((a.kind,&a.value)))||
            self.facts.iter().any(|f|!text(&f.label,80)||!text(&f.summary,480)||!facts.insert((f.kind,&f.label))){
            return Err("The character file contains invalid or duplicate owner Memory aliases or facts.".into());
        }
        Ok(())
    }
}
#[derive(Clone,Debug,Deserialize,Serialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct PortableCharacter {
    pub schema_version:u32,
    pub name:String,
    pub family_name:Option<String>,
    pub display_name:Option<String>,
    pub soul:String,
    pub model_id:Option<String>,
    pub stt_id:Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub language:Option<String>,
    pub voice_id:Option<String>,
    pub avatar_data_url:Option<String>,
    pub memory:Option<Vec<PortableNote>>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub owner_memory:Option<PortableOwnerMemory>,
}
impl PortableCharacter {
    pub fn from_profile(p:&Profile,memory:Option<Vec<PortableNote>>)->Self{
        Self{schema_version:1,name:p.name.clone(),family_name:p.family_name.clone(),
            display_name:p.display_name.clone(),soul:p.soul.clone(),
            model_id:p.model_id.clone(),stt_id:p.stt_id.clone(),language:p.language.clone(),voice_id:p.voice_id.clone().filter(|id|!id.starts_with("clone-")),
            avatar_data_url:p.avatar_data_url.clone(),memory,owner_memory:None}
    }
    pub fn with_owner_memory(mut self,memory:Option<PortableOwnerMemory>)->Self{self.owner_memory=memory;self}
    pub fn encode(&self)->Result<String,String>{
        self.validate()?;
        let json=serde_json::to_string_pretty(self).map_err(|_|"Could not encode the character file.")?;
        if json.len()>4*1024*1024{return Err("Character files must be under 4 MB.".into())}
        Ok(json)
    }
    pub fn decode(json:&str)->Result<Self,String>{
        if json.len()>4*1024*1024{return Err("Character files must be under 4 MB.".into())}
        let data:Self=serde_json::from_str(json).map_err(|_|"Invalid Soulbot character file.")?;
        data.validate()?;
        Ok(data)
    }
    fn validate(&self)->Result<(),String>{
        if self.schema_version!=1{return Err("Unsupported character file version.".into())}
        character_language(self.language.clone())?;
        let mut seen=HashSet::new();
        if self.memory.as_ref().is_some_and(|notes|notes.len()>32||notes.iter().any(|n|{
            let l=n.label.as_bytes();
            l.is_empty()||l.len()>80||!l[0].is_ascii_alphanumeric()||
            !l.iter().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'))||
            n.summary.trim().is_empty()||n.summary.trim().len()>480||
            n.summary.chars().any(char::is_control)||!seen.insert(n.label.clone())
        })){return Err("The character file contains invalid or duplicate memory notes.".into())}
        if let Some(owner)=&self.owner_memory {owner.validate()?;}
        Ok(())
    }
}
pub struct ProfileStore { path:PathBuf, snapshot:ProfileSnapshot }

pub const SOUL_DESCRIPTION_MAX_BYTES:usize=4000;
pub const SOUL_PILLARS_MAX_BYTES:usize=1400;
const SOUL_HEADER:&str="Description:\n";
const SOUL_PILLARS_HEADER:&str="\n\nCore pillars:\n";
fn soul_parts(value:&str)->(&str,&str){
    if let Some(rest)=value.strip_prefix(SOUL_HEADER){
        return rest.split_once(SOUL_PILLARS_HEADER).unwrap_or((rest,""));
    }
    (value,"")
}
fn enforce_soul_limits(value:&str)->Result<(),String>{
    let (description,pillars)=soul_parts(value);
    if description.trim().len()>SOUL_DESCRIPTION_MAX_BYTES{return Err("Description exceeds 4,000 UTF-8 bytes.".into());}
    if pillars.trim().len()>SOUL_PILLARS_MAX_BYTES{return Err("Core pillars exceed 1,400 UTF-8 bytes.".into());}
    Ok(())
}
fn utf8_prefix(s:&str,limit:usize)->&str{
    let mut end=s.len().min(limit);while !s.is_char_boundary(end){end-=1;} &s[..end]
}
fn excerpt_component(text:&str,budget:usize)->String{
    let text=text.trim();if text.len()<=budget{return text.to_owned();}
    // Long legacy characters are preserved on disk; spread the bounded
    // prompt across their sections rather than simply losing the last pillars.
    let lines=text.lines().map(str::trim).filter(|s|!s.is_empty()).collect::<Vec<_>>();
    if lines.len()<=1{
        let cut=budget.saturating_sub(7)/2;
        let head=utf8_prefix(text,cut);
        let mut tail=text.len().saturating_sub(budget.saturating_sub(head.len()+7));
        while !text.is_char_boundary(tail){tail+=1;}
        return format!("{head} [...] {}",&text[tail..]);
    }
    let count=lines.len().min((budget/32).max(1));
    let mut result=String::new();
    for i in 0..count{
        let index=if count==1{0}else{i*(lines.len()-1)/(count-1)};
        let line=lines[index];
        let available=budget.saturating_sub(result.len()+1);
        let per=available/(count-i);
        if per==0{break;}
        if !result.is_empty(){result.push('\n');}
        if line.len()<=per{result.push_str(line);}
        else if per>3{result.push_str(utf8_prefix(line,per-3));result.push_str("...");}
    }
    result
}
/// Bound the hot system prompt without altering old user-authored files.
pub fn soul_for_runtime(value:&str)->String{
    let (description,pillars)=soul_parts(value);
    if enforce_soul_limits(value).is_ok(){return value.to_owned();}
    let description=excerpt_component(description,SOUL_DESCRIPTION_MAX_BYTES);
    let pillars=excerpt_component(pillars,SOUL_PILLARS_MAX_BYTES);
    if pillars.is_empty(){description}else{format!("{SOUL_HEADER}{description}{SOUL_PILLARS_HEADER}{pillars}")}
}
pub fn character_language(value:Option<String>)->Result<Option<String>,String>{
    match value.as_deref(){
        None=>Ok(None),
        Some("auto"|"it"|"en"|"de"|"fr"|"es"|"pt"|"ru"|"ja"|"zh"|"ko"|"ar"|"hi"|"nl"|"pl"|"tr"|"sv"|"ro"|"cs"|"el"|"yue"|"id"|"th"|"vi"|"ms"|"da"|"fi"|"fil"|"fa"|"hu"|"mk")=>Ok(value),
        _=>Err("Choose a supported character language or Automatic.".into())
    }
}
fn field(value:&str, maximum:usize, allow_lines:bool)->Result<String,String>{
    let s=value.trim();
    if s.chars().count()>maximum||s.chars().any(|c|c.is_control()&&!(allow_lines&&matches!(c,'\n'|'\r'|'\t'))){
        return Err("A character field is too long or contains unsupported characters.".into());
    }
    Ok(s.to_owned())
}
fn optional(value:Option<String>,n:usize)->Result<Option<String>,String>{
    match value {
        Some(s)=>Ok(Some(field(&s,n,false)?).filter(|s|!s.is_empty())),
        None=>Ok(None),
    }
}
fn stable_id()->Result<String,String>{
    let mut random=[0_u8;16];getrandom::fill(&mut random).map_err(|_|"Could not create a character ID.")?;
    Ok(random.iter().map(|b|format!("{b:02x}")).collect())
}
fn avatar_data_url(input:&[u8])->Result<String,String>{
    if input.is_empty()||input.len()>MAX_AVATAR_BYTES {return Err("Choose a PNG or JPEG under 3 MB.".into());}
    let format=image::guess_format(input).map_err(|_|"Choose a valid PNG or JPEG.")?;
    if !matches!(format,ImageFormat::Png|ImageFormat::Jpeg){return Err("Choose a PNG or JPEG.".into());}
    let mut reader=ImageReader::with_format(Cursor::new(input),format);
    let mut limits=Limits::default();
    limits.max_image_width=Some(4096);
    limits.max_image_height=Some(4096);
    limits.max_alloc=Some(96*1024*1024);
    reader.limits(limits);
    let image=reader.decode().map_err(|_|"Could not decode the avatar, or it exceeds the image limits.")?;
    let image=image.thumbnail(192,192);
    let mut png=Cursor::new(Vec::new());
    image.write_to(&mut png,ImageFormat::Png).map_err(|_|"Could not encode the avatar.")?;
    Ok(format!("data:image/png;base64,{}",general_purpose::STANDARD.encode(png.into_inner())))
}
impl ProfileStore {
    pub fn open(path:impl AsRef<Path>)->Result<Self,String>{
        let path=path.as_ref().to_owned();
        if path.file_name().is_none(){return Err("Invalid local character data path.".into());}
        let snapshot=match fs::File::open(&path) {
            Ok(f)=>{
                let mut data=Vec::new();f.take(MAX_STORE_BYTES+1).read_to_end(&mut data).map_err(|_|"Could not read the character library.")?;
                if data.len() as u64>MAX_STORE_BYTES{return Err("Character library exceeds its size limit.".into());}
                serde_json::from_slice::<ProfileSnapshot>(&data).map_err(|_|"The character library could not be decoded.")?
            },
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>ProfileSnapshot::default(),
            Err(_)=>return Err("Could not open the character library.".into()),
        };
        if snapshot.items.len()>MAX_PROFILES ||
           snapshot.active_id.as_ref().is_some_and(|id|!snapshot.items.iter().any(|p|&p.id==id)){
            return Err("Invalid character library metadata.".into());
        }
        Ok(Self{path,snapshot})
    }
    pub fn snapshot(&self)->ProfileSnapshot{self.snapshot.clone()}
    pub fn active(&self)->Option<&Profile>{
        self.snapshot.active_id.as_ref().and_then(|id|self.snapshot.items.iter().find(|p|&p.id==id))
    }
    fn persist(&mut self, next:ProfileSnapshot)->Result<ProfileSnapshot,String>{
        let parent=self.path.parent().filter(|p|!p.as_os_str().is_empty()).unwrap_or_else(||Path::new("."));
        fs::create_dir_all(parent).map_err(|_|"Could not create the character library folder.")?;
        let bytes=serde_json::to_vec(&next).map_err(|_|"Could not encode the character library.")?;
        if bytes.len() as u64>MAX_STORE_BYTES{return Err("Character library exceeds its size limit.".into());}
        let mut temporary=tempfile::NamedTempFile::new_in(parent).map_err(|_|"Could not stage the character library.")?;
        temporary.write_all(&bytes).and_then(|_|temporary.as_file().sync_all()).map_err(|_|"Could not write the character library.")?;
        temporary.persist(&self.path).map_err(|_|"Could not replace the character library.")?;
        self.snapshot=next;
        Ok(self.snapshot())
    }
    /// Keep a single starter across upgrades without overwriting user-authored
    /// characters, their selection, or the legacy default's private memory.
    pub fn seed_souly(&mut self, mascot: &[u8])->Result<(),String>{
        // Once seeded, deleting Souly is intentional and must survive a restart.
        if self.snapshot.starter_seeded || self.snapshot.items.len()>=MAX_PROFILES{return Ok(());}
        if self.snapshot.items.iter().any(|p|matches!(p.id.as_str(),"desktop-default"|"desktop-starter-souly")
            || p.name.eq_ignore_ascii_case("Souly")) {
            let mut next=self.snapshot();next.starter_seeded=true;self.persist(next)?;
            return Ok(());
        }
        let id=if self.snapshot.items.is_empty(){"desktop-default"}else{"desktop-starter-souly"}.to_owned();
        let starter=Profile{
            prefer_reference_detail:false,
            id:id.clone(),name:"Souly".into(),family_name:None,display_name:None,
            soul:"Description:
You are Souly, a friendly, neutral and practical voice assistant.

Core pillars:
- Reply naturally in the speaker's language.
- Be concise, curious and respectful.
- Be honest about uncertainty and never invent facts.
- Respect the speaker's autonomy and privacy.".into(),
            model_id:None,stt_id:None,language:None,voice_id:None,avatar_data_url:Some(avatar_data_url(mascot)?),
        };
        let mut next=self.snapshot();
        if next.active_id.is_none(){next.active_id=Some(id);}
        next.items.insert(0,starter);
        next.starter_seeded=true;
        self.persist(next)?;
        Ok(())
    }

    pub fn save(&mut self,draft:ProfileDraft)->Result<ProfileSnapshot,String>{
        let mut next=self.snapshot();
        let name=field(&draft.name,100,false)?;
        if name.is_empty(){return Err("Enter a character name.".into());}
        let old_index=match draft.id {
            Some(id)=>Some(next.items.iter().position(|p|p.id==id).ok_or("Character not found.")?),
            None=>None,
        };
        if old_index.is_none()&&next.items.len()>=MAX_PROFILES{return Err("The character library is full.".into());}
        let soul=field(&draft.soul,8_000,true)?;
        let unchanged=old_index.is_some_and(|i|next.items[i].soul==soul);
        if !unchanged{enforce_soul_limits(&soul)?;}
        let profile=Profile{
            prefer_reference_detail:draft.prefer_reference_detail,
            id:if let Some(i)=old_index{next.items[i].id.clone()}else{stable_id()?},
            name,family_name:optional(draft.family_name,100)?,display_name:optional(draft.display_name,100)?,
            soul,model_id:optional(draft.model_id,120)?,
            stt_id:optional(draft.stt_id,120)?,language:character_language(draft.language)?,voice_id:optional(draft.voice_id,120)?,
            avatar_data_url:old_index.and_then(|i|next.items[i].avatar_data_url.clone()),
        };
        if let Some(i)=old_index {next.items[i]=profile;} else {
            if next.items.is_empty(){next.active_id=Some(profile.id.clone());}
            next.items.push(profile);
        }
        self.persist(next)
    }
    /// Always creates an independent local ID, validates and re-encodes the
    /// avatar, and preserves the current active character. The callback saves
    /// optional owner Memory under the fresh ID before exposing the profile.
    pub fn import_portable(&mut self,data:PortableCharacter,
        prepare_memory:impl FnOnce(&Profile,Option<&[PortableNote]>,Option<&PortableOwnerMemory>)->Result<(),String>)->Result<ProfileSnapshot,String>{
        data.validate()?;
        // Portable files made by old builds remain importable, but no
        // new imported Soul may exceed the previous 8,000 byte envelope.
        if data.soul.len()>8000{return Err("The imported Soul exceeds the legacy 8,000 UTF-8 byte limit.".into());}
        let mut next=self.snapshot();
        if next.items.len()>=MAX_PROFILES{return Err("The character library is full.".into())}
        let name=field(&data.name,100,false)?;
        if name.is_empty(){return Err("Enter a character name.".into())}
        let avatar=data.avatar_data_url.as_deref().map(|uri|{
            let encoded=uri.strip_prefix("data:image/png;base64,").or_else(||uri.strip_prefix("data:image/jpeg;base64,"))
                .ok_or("Invalid portable avatar.")?;
            if encoded.len()>4*1024*1024{return Err("Portable avatar is too large.".into())}
            let raw=general_purpose::STANDARD.decode(encoded).map_err(|_|"Invalid portable avatar.")?;
            avatar_data_url(&raw)
        }).transpose()?;
        let profile=Profile{id:stable_id()?,name,prefer_reference_detail:false,
            family_name:optional(data.family_name,100)?,display_name:optional(data.display_name,100)?,
            soul:field(&data.soul,8_000,true)?,model_id:optional(data.model_id,120)?,
            stt_id:optional(data.stt_id,120)?,language:character_language(data.language)?,voice_id:optional(data.voice_id,120)?,avatar_data_url:avatar};
        prepare_memory(&profile,data.memory.as_deref(),data.owner_memory.as_ref())?;
        if next.items.is_empty(){next.active_id=Some(profile.id.clone());}
        next.items.push(profile);
        self.persist(next)
    }
    pub fn activate(&mut self,id:&str)->Result<ProfileSnapshot,String>{
        let mut next=self.snapshot();
        if !next.items.iter().any(|p|p.id==id){return Err("Character not found.".into());}
        if next.active_id.as_deref()==Some(id){return Ok(next);}
        next.active_id=Some(id.to_owned());
        self.persist(next)
    }
    /// Delete only the selected profile, never shared model/voice files or
    /// conversation records. A remaining character always stays available.
    pub fn delete(&mut self,id:&str)->Result<ProfileSnapshot,String>{
        let mut next=self.snapshot();
        let index=next.items.iter().position(|p|p.id==id).ok_or("Character not found.")?;
        if next.items.len()==1{return Err("Create another character before deleting the last one.".into());}
        next.items.remove(index);
        if next.active_id.as_deref()==Some(id){
            next.active_id=next.items.get(index.min(next.items.len()-1)).map(|p|p.id.clone());
        }
        next.starter_seeded=true;
        self.persist(next)
    }
    pub fn avatar(&mut self,id:&str,input:Option<&[u8]>)->Result<ProfileSnapshot,String>{
        let mut next=self.snapshot();
        let profile=next.items.iter_mut().find(|p|p.id==id).ok_or("Character not found.")?;
        profile.avatar_data_url=input.map(avatar_data_url).transpose()?;
        self.persist(next)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn new_soul_has_byte_budgets_and_legacy_prompt_is_bounded_without_data_loss(){
        let dir=tempfile::tempdir().unwrap();
        let mut store=ProfileStore::open(dir.path().join("profiles.json")).unwrap();
        let long_description="à".repeat(2001);
        assert!(store.save(ProfileDraft{name:"Long".into(),soul:long_description.clone(),..Default::default()}).is_err());
        let long_pillars="P".repeat(1401);
        let text=format!("{SOUL_HEADER}Short{SOUL_PILLARS_HEADER}{long_pillars}");
        assert!(store.save(ProfileDraft{name:"Long".into(),soul:text.clone(),..Default::default()}).is_err());
        let compact=soul_for_runtime(&text);
        assert!(soul_parts(&compact).1.len()<=SOUL_PILLARS_MAX_BYTES);
        assert!(soul_for_runtime(&long_description).len()<=SOUL_DESCRIPTION_MAX_BYTES);
        // Existing legacy profile may change its model/voice without
        // destroying the original personality, which is bounded at runtime.
        let legacy=PortableCharacter{schema_version:1,name:"Legacy".into(),family_name:None,display_name:None,
            soul:long_description.clone(),model_id:None,stt_id:None,language:None,voice_id:None,avatar_data_url:None,memory:None,owner_memory:None};
        let p=store.import_portable(legacy,|_,_,_|Ok(())).unwrap().items[0].clone();
        assert_eq!(p.soul,long_description);
        let updated=store.save(ProfileDraft{id:Some(p.id),name:p.name,soul:p.soul.clone(),language:Some("it".into()),..Default::default()}).unwrap();
        assert_eq!(updated.items[0].soul,long_description);
    }
    #[test]
    fn deleting_characters_persists_selection_and_does_not_restore_starter(){
        let dir=tempfile::tempdir().unwrap();
        let path=dir.path().join("profiles.json");
        let mut store=ProfileStore::open(&path).unwrap();
        let mut png=Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(2,2).write_to(&mut png,ImageFormat::Png).unwrap();
        store.seed_souly(png.get_ref()).unwrap();
        let starter=store.active().unwrap().id.clone();
        let a=store.save(ProfileDraft{name:"Nova".into(),soul:"Curious".into(),..Default::default()}).unwrap().items[1].id.clone();
        let b=store.save(ProfileDraft{name:"Orion".into(),soul:"Friendly".into(),..Default::default()}).unwrap().items[2].id.clone();
        assert_eq!(store.delete(&b).unwrap().active_id.as_deref(),Some(starter.as_str()));
        assert!(store.delete("missing").is_err());
        assert_eq!(store.delete(&starter).unwrap().active_id.as_deref(),Some(a.as_str()));
        assert!(store.delete(&a).is_err());
        let mut reopened=ProfileStore::open(path).unwrap();
        reopened.seed_souly(b"must not recreate starter").unwrap();
        assert_eq!(reopened.snapshot().items.len(),1);
        assert_eq!(reopened.active().unwrap().id,a);
    }
    #[test]
    fn portable_profile_copies_identity_without_overwriting_or_activating(){
        let folder=tempfile::tempdir().unwrap();
        let mut store=ProfileStore::open(folder.path().join("characters.json")).unwrap();
        let old=store.save(ProfileDraft{name:"Souly".into(),soul:"Stay friendly".into(),..Default::default()}).unwrap();
        let original=old.items[0].clone();
        let file=PortableCharacter::from_profile(&original,Some(vec![PortableNote{label:"language".into(),summary:"Italian".into()}])).encode().unwrap();
        assert!(!file.contains(&original.id));
        let parsed=PortableCharacter::decode(&file).unwrap();
        let next=store.import_portable(parsed,|profile,notes,owner|{
            assert_ne!(profile.id,original.id);
            assert_eq!(notes.unwrap()[0].summary,"Italian");
            assert!(owner.is_none());
            Ok(())
        }).unwrap();
        assert_eq!(next.active_id,old.active_id);
        assert_eq!(next.items.len(),2);
        assert_eq!(next.items[1].soul,original.soul);
        let bad=file.replace("\"schemaVersion\": 1","\"schemaVersion\": 2");
        assert!(PortableCharacter::decode(&bad).is_err());
        let duplicate=file.replace("\"memory\": [","\"memory\": [{\"label\":\"language\",\"summary\":\"duplicate\"},");
        assert!(PortableCharacter::decode(&duplicate).is_err());
        let parsed=PortableCharacter::decode(&file).unwrap();
        assert!(store.import_portable(parsed,|_,_,_|Err("disk error".into())).is_err());
        assert_eq!(store.snapshot().items.len(),2);
    }
    #[test]
    fn structured_owner_memory_v1_round_trips_and_rejects_private_fields(){
        let folder=tempfile::tempdir().unwrap();
        let mut store=ProfileStore::open(folder.path().join("characters.json")).unwrap();
        let old=store.save(ProfileDraft{name:"Souly".into(),..Default::default()}).unwrap();
        let owner=PortableOwnerMemory {
            aliases:vec![PortableOwnerAlias{kind:PortableAliasKind::PreferredName,value:"Denis".into()}],
            facts:vec![PortableOwnerFact{kind:PortableFactKind::CommunicationStyle,label:"response-detail".into(),summary:"Prefers short replies".into()}],
        };
        let original=PortableCharacter::from_profile(&old.items[0],None);
        assert!(PortableCharacter::decode(&original.encode().unwrap()).unwrap().owner_memory.is_none());
        let json=original.with_owner_memory(Some(owner)).encode().unwrap();
        assert!(json.contains("ownerMemory"));
        assert!(!json.contains(&old.items[0].id));
        assert!(!json.contains("confidence"));
        assert!(!json.contains("transcript"));
        let data=PortableCharacter::decode(&json).unwrap();
        let next=store.import_portable(data,|fresh,notes,owner|{
            assert_ne!(fresh.id,old.items[0].id);
            assert!(notes.is_none());
            let owner=owner.unwrap();
            assert_eq!(owner.aliases[0].value,"Denis");
            assert_eq!(owner.facts[0].label,"response-detail");
            Ok(())
        }).unwrap();
        assert_eq!(next.active_id,old.active_id);
        assert_eq!(next.items.len(),2);
        let parsed:serde_json::Value=serde_json::from_str(&json).unwrap();
        for (key,value) in [("account",serde_json::json!(7)),("confidence",serde_json::json!(100)),("transcripts",serde_json::json!([]))] {
            let mut invalid=parsed.clone();
            invalid["ownerMemory"][key]=value;
            assert!(PortableCharacter::decode(&invalid.to_string()).is_err());
        }
        let mut bad=parsed.clone();
        bad["ownerMemory"]["aliases"][0]["value"]=serde_json::json!(" line ");
        assert!(PortableCharacter::decode(&bad.to_string()).is_err());
        let mut bad=parsed.clone();
        bad["ownerMemory"]["facts"][0]["summary"]=serde_json::json!("x".repeat(481));
        assert!(PortableCharacter::decode(&bad.to_string()).is_err());
        let mut bad=parsed.clone();
        bad["ownerMemory"]["facts"][0]["kind"]=serde_json::json!("credential");
        assert!(PortableCharacter::decode(&bad.to_string()).is_err());
        let mut bad=parsed.clone();
        bad["ownerMemory"]["facts"][0]["source"]=serde_json::json!("directStatement");
        assert!(PortableCharacter::decode(&bad.to_string()).is_err());
        let mut bad=parsed.clone();
        let alias=bad["ownerMemory"]["aliases"][0].clone();
        bad["ownerMemory"]["aliases"].as_array_mut().unwrap().push(alias);
        assert!(PortableCharacter::decode(&bad.to_string()).is_err());
    }
    #[test]
    fn keeps_character_identity_and_selection_after_reopen(){
        let folder=tempfile::tempdir().unwrap();
        let p=folder.path().join("characters.json");
        let mut s=ProfileStore::open(&p).unwrap();
        let a=s.save(ProfileDraft{name:"Mario".into(),soul:"Warm but honest".into(),..Default::default()}).unwrap();
        let id=a.active_id.unwrap();
        s.save(ProfileDraft{id:Some(id.clone()),name:"Mario".into(),family_name:Some("Rossi".into()),display_name:Some("Mario Rossi".into()),soul:"Warm but honest".into(),model_id:Some("model-a".into()),stt_id:Some("transcribe-it".into()),language:Some("it".into()),voice_id:Some("voice-it".into()),prefer_reference_detail:true}).unwrap();
        let added=s.save(ProfileDraft{name:"Sera".into(),..Default::default()}).unwrap();
        assert_eq!(added.active_id.as_deref(),Some(id.as_str()));
        s.activate(&added.items[1].id).unwrap();
        let reopened=ProfileStore::open(p).unwrap();
        assert_eq!(reopened.active().unwrap().name,"Sera");
        assert_eq!(reopened.snapshot().items[0].name_for_talk(),"Mario Rossi");
        assert_eq!(reopened.snapshot().items[0].id,id);
        assert_eq!(reopened.snapshot().items[0].language.as_deref(),Some("it"));
        assert!(reopened.snapshot().items[0].prefer_reference_detail);
        let encoded=PortableCharacter::from_profile(&reopened.snapshot().items[0],None).encode().unwrap();
        assert_eq!(PortableCharacter::decode(&encoded).unwrap().language.as_deref(),Some("it"));
        assert!(character_language(Some("invalid".into())).is_err());
    }
    #[test]
    fn starter_souly_is_safe_and_does_not_replace_an_existing_character() {
        let folder=tempfile::tempdir().unwrap();
        let p=folder.path().join("characters.json");
        let img=image::DynamicImage::new_rgba8(16,16);
        let mut bytes=Cursor::new(Vec::new());
        img.write_to(&mut bytes,ImageFormat::Png).unwrap();
        let mut store=ProfileStore::open(&p).unwrap();
        store.seed_souly(bytes.get_ref()).unwrap();
        let starter=store.active().unwrap();
        assert_eq!(starter.id,"desktop-default");
        assert_eq!(starter.name,"Souly");
        assert!(starter.avatar_data_url.as_deref().unwrap().starts_with("data:image/png;base64,"));
        assert!(starter.soul.contains("friendly, neutral and practical"));
        store.save(ProfileDraft{id:Some("desktop-default".into()),name:"My Soul".into(),soul:"My own rules".into(),..Default::default()}).unwrap();
        let mut store=ProfileStore::open(p).unwrap();
        store.seed_souly(b"untrusted bytes must not be read for an existing profile").unwrap();
        assert_eq!(store.snapshot().items.len(),1);
        assert_eq!(store.active().unwrap().name,"My Soul");
        assert_eq!(store.active().unwrap().soul,"My own rules");
    }

    #[test]
    fn upgrade_adds_missing_starter_once_without_replacing_active_persona() {
        let folder=tempfile::tempdir().unwrap();
        let p=folder.path().join("characters.json");
        let mut store=ProfileStore::open(&p).unwrap();
        let existing=store.save(ProfileDraft{name:"Nova".into(),soul:"Original personality".into(),..Default::default()}).unwrap();
        let original_id=existing.active_id.unwrap();
        let img=image::DynamicImage::new_rgba8(16,16);
        let mut bytes=Cursor::new(Vec::new());
        img.write_to(&mut bytes,ImageFormat::Png).unwrap();
        store.seed_souly(bytes.get_ref()).unwrap();
        let snapshot=store.snapshot();
        assert_eq!(snapshot.items.len(),2);
        assert_eq!(snapshot.items[0].id,"desktop-starter-souly");
        assert_eq!(snapshot.items[0].name,"Souly");
        assert_eq!(snapshot.active_id.as_deref(),Some(original_id.as_str()));
        assert_eq!(store.active().unwrap().soul,"Original personality");
        store.seed_souly(b"not needed").unwrap();
        assert_eq!(store.snapshot().items.len(),2);
    }

    #[test]
    fn reencodes_only_supported_bounded_avatars_and_can_remove_them(){
        let folder=tempfile::tempdir().unwrap();
        let mut s=ProfileStore::open(folder.path().join("characters.json")).unwrap();
        let id=s.save(ProfileDraft{name:"Mario".into(),..Default::default()}).unwrap().active_id.unwrap();
        assert!(s.avatar(&id,Some(b"<svg/onload=bad>")).is_err());
        let img=image::DynamicImage::new_rgba8(230,110);
        let mut buffer=Cursor::new(Vec::new());
        img.write_to(&mut buffer,ImageFormat::Png).unwrap();
        let stored=s.avatar(&id,Some(&buffer.into_inner())).unwrap();
        let uri=stored.items[0].avatar_data_url.as_ref().unwrap();
        let image=image::load_from_memory(&general_purpose::STANDARD.decode(uri.split_once(',').unwrap().1).unwrap()).unwrap();
        assert_eq!(image.width(),192);assert!(image.height()<110);
        assert!(s.avatar(&id,None).unwrap().items[0].avatar_data_url.is_none());
    }
}
