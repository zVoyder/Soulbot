use crate::TalkError;

const MAX_BYTES: usize = 8 * 1024 * 1024;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WaveFormat {
    pub channels: u16,
    pub sample_rate: u32,
    pub frames: usize,
}

pub fn validate_wave(input: &[u8]) -> Result<WaveFormat, TalkError> {
    let invalid = || TalkError::InvalidAudio;
    if input.len() < 44 || input.len() > MAX_BYTES || input.get(0..4) != Some(b"RIFF")
        || input.get(8..12) != Some(b"WAVE") {
        return Err(invalid());
    }
    let le_u32 = |p| -> Option<u32> { Some(u32::from_le_bytes(input.get(p..p+4)?.try_into().ok()?)) };
    let le_u16 = |p| -> Option<u16> { Some(u16::from_le_bytes(input.get(p..p+2)?.try_into().ok()?)) };
    if le_u32(4) != Some((input.len() - 8) as u32) { return Err(invalid()); }
    let mut format = None;
    let mut frames = None;
    let mut p:usize = 12;
    while p + 8 <= input.len() {
        let kind = &input[p..p+4];
        let size = le_u32(p+4).ok_or_else(invalid)? as usize;
        let begin=p+8;
        let end=begin.checked_add(size).ok_or_else(invalid)?;
        if end > input.len() { return Err(invalid()); }
        if kind == b"fmt " {
            if format.is_some() || size < 16 || le_u16(begin) != Some(1) { return Err(invalid()); }
            let channels=le_u16(begin+2).ok_or_else(invalid)?;
            let rate=le_u32(begin+4).ok_or_else(invalid)?;
            let block=le_u16(begin+12).ok_or_else(invalid)?;
            if !(1..=2).contains(&channels) || !(8_000..=48_000).contains(&rate)
                || le_u16(begin+14)!=Some(16) || block!=channels*2 || le_u32(begin+8)!=Some(rate*block as u32) {
                return Err(invalid());
            }
            format=Some((channels,rate,block as usize));
        }
        if kind == b"data" {
            let (_,rate,block)=format.ok_or_else(invalid)?;
            if frames.is_some()||size==0||size%block!=0||size/block>rate as usize*45 { return Err(invalid()); }
            frames=Some(size/block);
        }
        p=end.checked_add(size&1).ok_or_else(invalid)?;
    }
    if p!=input.len(){return Err(invalid());}
    let (channels,sample_rate,_)=format.ok_or_else(invalid)?;
    Ok(WaveFormat{channels,sample_rate,frames:frames.ok_or_else(invalid)?})
}
