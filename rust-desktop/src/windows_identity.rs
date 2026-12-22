//! Read-only identity of the current desktop user. No account credentials,
//! account enumeration, persistence or network client. Call the blocking
//! accessor on a worker thread (not the UI/event loop).
use serde::Serialize;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsIdentity {
    pub display_name: String,
    pub initials: String,
    pub avatar_data_url: Option<String>,
}

fn clean_name(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.contains('@') || value.chars().any(|c| c.is_control()) {
        return None;
    }
    let value: String = value.chars().take(80).collect();
    (!value.is_empty()).then_some(value)
}
fn initials(name: &str) -> String {
    let mut result = String::new();
    for word in name.split_whitespace().take(2) {
        if let Some(ch) = word.chars().find(|c| c.is_alphanumeric()) {
            result.extend(ch.to_uppercase().take(1));
        }
    }
    if result.is_empty() { "LU".into() } else { result }
}

pub fn current_identity() -> WindowsIdentity {
    #[cfg(windows)]
    let (name, avatar) = native::read();
    #[cfg(not(windows))]
    let (name, avatar): (Option<String>, Option<String>) = (None, None);
    let display_name = name.unwrap_or_else(|| "Local user".into());
    WindowsIdentity { initials: initials(&display_name), display_name, avatar_data_url: avatar }
}

#[cfg(windows)]
mod native {
    use super::clean_name;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use image::{ImageFormat, ImageReader, Limits};
    use std::{ffi::c_void, io::Cursor, ptr, thread, time::{Duration, Instant}};
    use windows::{core::Interface, Foundation::IPropertyValue, Storage::Streams::DataReader,
        System::{KnownUserProperties, User, UserPictureSize}, Win32::System::WinRT::{RoInitialize,RoUninitialize,RO_INIT_MULTITHREADED}};

    const NAME_MAX:usize=512;
    const MAX_IMAGE:usize=3*1024*1024;
    const MAX_IMAGE_SIDE:u32=2048;
    #[link(name="secur32")]
    unsafe extern "system" {
        fn GetUserNameExW(format:u32, buffer:*mut u16, size:*mut u32)->u8;
    }
    #[link(name="advapi32")]
    unsafe extern "system" {
        fn GetUserNameW(buffer:*mut u16, size:*mut u32)->i32;
    }
    #[link(name="netapi32")]
    unsafe extern "system" {
        fn NetUserGetInfo(server:*const u16, user:*const u16, level:u32, output:*mut *mut u8)->u32;
        fn NetApiBufferFree(buffer:*mut c_void)->u32;
    }
    #[repr(C)]
    struct UserInfo10 { name:*mut u16, comment:*mut u16, user_comment:*mut u16, full_name:*mut u16 }
    struct NetBuffer(*mut u8);
    impl Drop for NetBuffer { fn drop(&mut self){ if !self.0.is_null(){unsafe {NetApiBufferFree(self.0.cast());}} } }
    fn buffer_name(buffer:&[u16])->Option<String>{
        let len=buffer.iter().position(|v|*v==0)?;
        clean_name(&String::from_utf16(&buffer[..len]).ok()?)
    }
    fn current_os_user()->Option<([u16;NAME_MAX],String)> {
        let mut buf=[0u16;NAME_MAX];let mut len=buf.len() as u32;
        if unsafe{GetUserNameW(buf.as_mut_ptr(), &mut len)} == 0 {return None;}
        let name=buffer_name(&buf)?;Some((buf,name))
    }
    fn display_name_ex()->Option<String>{
        let mut buf=[0u16;NAME_MAX];let mut len=buf.len() as u32;
        // EXTENDED_NAME_FORMAT::NameDisplay; documented unavailable for local-only users.
        if unsafe{GetUserNameExW(3,buf.as_mut_ptr(),&mut len)} == 0{return None;}
        buffer_name(&buf)
    }
    fn local_full_name(user:&[u16;NAME_MAX])->Option<String>{
        let mut raw=ptr::null_mut();
        // NULL server = local computer only. Level 10 contains public-facing
        // account metadata; read only its full_name field, never the comments.
        let status=unsafe{NetUserGetInfo(ptr::null(),user.as_ptr(),10,&mut raw)};
        let buffer=NetBuffer(raw);
        if status!=0 || raw.is_null(){return None;}
        let full=unsafe{(*buffer.0.cast::<UserInfo10>()).full_name};
        if full.is_null(){return None;}
        // OS-returned NUL-terminated pointer within the owned NetAPI buffer.
        let mut units=Vec::new();
        for i in 0..NAME_MAX {let unit=unsafe{*full.add(i)};if unit==0{return clean_name(&String::from_utf16(&units).ok()?);}units.push(unit);}
        None
    }

    // Windows Runtime operation completion is bounded; never block waiting
    // indefinitely on a capability broker or use UserInformation (deprecated).
    macro_rules! completed {
        ($operation:expr,$deadline:expr)=>{{
            let op=$operation.ok()?;
            loop {
                match op.Status().ok()?.0 {
                    1=>break op.GetResults().ok(), // AsyncStatus::Completed
                    0=>{},                        // AsyncStatus::Started
                    _=>break None,
                }
                if Instant::now()>=$deadline {let _=op.Cancel();break None;}
                thread::sleep(Duration::from_millis(12));
            }
        }};
    }
    struct RuntimeApartment;
    impl Drop for RuntimeApartment{fn drop(&mut self){unsafe{RoUninitialize();}}}
    fn runtime_name(user:&User,deadline:Instant)->Option<String>{
        let property=KnownUserProperties::DisplayName().ok()?;
        let value=completed!(user.GetPropertyAsync(&property),deadline)?;
        let string=value.cast::<IPropertyValue>().ok()?.GetString().ok()?;
        clean_name(&string.to_string_lossy())
    }
    fn runtime_picture(user:&User,deadline:Instant)->Option<String>{
        let picture=completed!(user.GetPictureAsync(UserPictureSize::Size208x208),deadline)?;
        let stream=completed!(picture.OpenReadAsync(),deadline)?;
        let count=usize::try_from(stream.Size().ok()?).ok()?;
        if !(1..=MAX_IMAGE).contains(&count){return None;}
        let reader=DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
        let loaded=completed!(reader.LoadAsync(count as u32),deadline)?;
        if loaded as usize!=count{return None;}
        let mut bytes=vec![0u8;count];reader.ReadBytes(&mut bytes).ok()?;
        encode_avatar(&bytes)
    }
    fn encode_avatar(bytes:&[u8])->Option<String>{
        if bytes.is_empty()||bytes.len()>MAX_IMAGE{return None;}
        let format=image::guess_format(bytes).ok()?;
        if !matches!(format,ImageFormat::Png|ImageFormat::Jpeg){return None;}
        let mut reader=ImageReader::with_format(Cursor::new(bytes),format);
        let mut limits=Limits::default();limits.max_image_width=Some(MAX_IMAGE_SIDE);limits.max_image_height=Some(MAX_IMAGE_SIDE);limits.max_alloc=Some(32*1024*1024);
        reader.limits(limits);
        let image=reader.decode().ok()?.thumbnail(192,192);
        let mut png=Cursor::new(Vec::new());image.write_to(&mut png,ImageFormat::Png).ok()?;
        if png.get_ref().len()>256*1024{return None;}
        Some(format!("data:image/png;base64,{}",STANDARD.encode(png.into_inner())))
    }
    pub(super) fn read()->(Option<String>,Option<String>){
        let local=current_os_user();
        // Local account name lookup is read-only. No Microsoft account sign-in,
        // registry scraping, external communication or enumeration of other users.
        let stable=display_name_ex().or_else(||local.as_ref().and_then(|(raw,_)|local_full_name(raw)));
        let fallback=local.map(|(_,name)|name);
        let from_runtime=thread::spawn(||{
            unsafe{RoInitialize(RO_INIT_MULTITHREADED).ok()?;}
            let _apartment=RuntimeApartment;
            let user=User::GetDefault().ok()?;
            let deadline=Instant::now()+Duration::from_secs(2);
            let name=runtime_name(&user,deadline);
            let picture=runtime_picture(&user,deadline);
            Some((name,picture))
        }).join().ok().flatten().unwrap_or((None,None));
        // Windows capability/policy may deny (especially unpackaged desktop).
        // Do not bypass it by reading historical account pictures or other users.
        (stable.or(from_runtime.0).or(fallback),from_runtime.1)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test] fn rejects_non_images_and_over_limit_bytes(){assert!(encode_avatar(b"<svg/onload=bad>").is_none());assert!(encode_avatar(&vec![0;MAX_IMAGE+1]).is_none());}
        #[test] fn reencodes_valid_image_as_bounded_png(){let im=image::DynamicImage::new_rgba8(320,180);let mut b=Cursor::new(Vec::new());im.write_to(&mut b,ImageFormat::Png).unwrap();let s=encode_avatar(b.get_ref()).unwrap();assert!(s.starts_with("data:image/png;base64,"));let bytes=STANDARD.decode(s.split_once(',').unwrap().1).unwrap();let decoded=image::load_from_memory(&bytes).unwrap();assert!(decoded.width()<=192&&decoded.height()<=192);}
    }
}
#[cfg(test)]
mod tests{use super::*;#[test]fn safe_display_names(){assert_eq!(clean_name(" Alex Rivera ").as_deref(),Some("Alex Rivera"));assert!(clean_name("a@b.test").is_none());assert!(clean_name("bad\nname").is_none());assert_eq!(initials("Alex Rivera"),"AR");assert_eq!(initials("Local user"),"LU");}}