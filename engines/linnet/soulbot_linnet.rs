// Soulbot private framed stdio adapter for LinnetTTS v0.3.0.
// The upstream runtime remains Apache-2.0; include its LICENSE and NOTICE.
use linnet_tts::{Linnet, Session, SynthParams, VoiceLatents};
use serde::Deserialize;
use std::io::{self, Read, Write};
use std::path::Path;
const FORMAT: &[u8] = b"{\"protocol\":1,\"encoding\":\"pcm16le\",\"rate\":24000,\"channels\":1}";
const MAX_REQUEST: usize = 8192;
const MAX_SAMPLES: usize = 24_000 * 30;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request { id:u64, op:String, text:String, language:String, speaker:String }
fn frame(out:&mut impl Write,tag:u8,id:u64,body:&[u8])->io::Result<()>{
    out.write_all(&((9+body.len()) as u32).to_le_bytes())?;
    out.write_all(&[tag])?; out.write_all(&id.to_le_bytes())?;
    out.write_all(body)?; out.flush()
}
fn run()->Result<(),Box<dyn std::error::Error>>{
    let args:Vec<_>=std::env::args_os().collect();
    if args.len()!=5||args[1]!="custom"||args[4]!="CPU"{return Err("Invalid Linnet startup".into())}
    let weights=Path::new(&args[2]); let token=Path::new(&args[3]);
    let dir=weights.parent().ok_or("Missing model directory")?;
    let model=Linnet::load(weights,token)?;
    if model.sample_rate()!=24_000{return Err("Unexpected sample rate".into())}
    let f1=model.voice_state(&VoiceLatents::load(dir.join("voices/linnet-en-f1.npy"))?)?;
    let m1=model.voice_state(&VoiceLatents::load(dir.join("voices/linnet-en-m1.npy"))?)?;
    let mut input=io::stdin().lock();let mut out=io::stdout().lock();
    frame(&mut out,1,0,FORMAT)?;
    let mut last_id=0;
    loop{
        let mut size=[0;4];match input.read_exact(&mut size){Ok(())=>{},Err(e) if e.kind()==io::ErrorKind::UnexpectedEof=>return Ok(()),Err(e)=>return Err(e.into())};
        let n=u32::from_le_bytes(size) as usize;
        if !(1..=MAX_REQUEST).contains(&n){return Err("Invalid request length".into())}
        let mut bytes=vec![0;n];input.read_exact(&mut bytes)?;
        let r:Request=serde_json::from_slice(&bytes)?;
        if r.id<=last_id||r.id>9_007_199_254_740_991{return Err("Invalid request ID".into())}
        last_id=r.id;
        let voice=match r.speaker.as_str(){"f1"=>Some(&f1),"m1"=>Some(&m1),_=>None};
        if r.op!="speak"||r.language!="english"||r.text.trim().is_empty()||r.text.len()>800||r.text.chars().any(char::is_control)||voice.is_none(){
            frame(&mut out,4,r.id,b"Invalid English voice request")?;continue
        }
        let params=SynthParams{threads:2,..Default::default()};
        let mut session=match Session::with_voice_state(&model,voice.unwrap(),params){Ok(s)=>s,Err(_)=>{frame(&mut out,4,r.id,b"Speech unavailable")?;continue}};
        if session.prime(&r.text).is_err(){frame(&mut out,4,r.id,b"Speech unavailable")?;continue}
        let mut samples=0;let mut failed=false;
        while let Some(chunk)=session.step(){
            if chunk.is_empty(){continue}
            samples+=chunk.len();
            if samples>MAX_SAMPLES||chunk.iter().any(|v|!v.is_finite()){failed=true;break}
            for block in chunk.chunks(24_000){
                // Convert to i16 before serializing; the float representation is not PCM.
                let pcm:Vec<u8>=block.iter().flat_map(|x|((x.clamp(-1.,1.)*32767.).round() as i16).to_le_bytes()).collect();
                frame(&mut out,2,r.id,&pcm)?;
            }
        }
        if failed||samples==0{frame(&mut out,4,r.id,b"Speech output invalid")?}else{frame(&mut out,3,r.id,b"")?}
    }
}
fn main(){if run().is_err(){std::process::exit(1)}}
