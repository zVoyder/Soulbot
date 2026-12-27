//! Explicitly selected, already-installed local Ollama models. Never contacts
//! an arbitrary host, pulls a model, signs in, or requests a cloud model.
use crate::ChatMessage;
use reqwest::blocking::Client;
use serde_json::{Value,json};
use std::{io::{BufRead,BufReader},sync::atomic::{AtomicBool,Ordering},time::Duration};

const BASE:&str="http://127.0.0.1:11434";
const PREFIX:&str="ollama:";
#[derive(Debug,Clone)]
pub struct Model {pub name:String,pub bytes:u64}
impl Model {pub fn id(&self)->String{format!("{PREFIX}{}",self.name)}}

fn local_name(name:&str)->bool{
    name.len()<=110&&!name.is_empty()&&
    name.bytes().all(|c|c.is_ascii_alphanumeric()||b":/_-.".contains(&c))&&
    !name.to_ascii_lowercase().contains("cloud")&&!name.starts_with('/')&&!name.contains("..")&&!name.contains("://")
}
pub fn selected_model(id:&str)->Option<&str>{id.strip_prefix(PREFIX).filter(|name|local_name(name))}
fn client(timeout:Duration)->Result<Client,String>{
    Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_millis(650)).timeout(timeout).build()
        .map_err(|_|"Cannot initialize local Ollama client.".into())
}
fn parse_models(data:&Value)->Vec<Model>{
    data.get("models").and_then(Value::as_array).into_iter().flatten().filter_map(|m|{
        let name=m.get("name")?.as_str()?;
        let bytes=m.get("size")?.as_u64()?;
        let digest=m.get("digest")?.as_str()?;
        if !local_name(name)||bytes<1024*1024||digest.len()!=64||
            !digest.bytes().all(|c|c.is_ascii_hexdigit())||
            ["remote_model","remote_host"].iter().any(|key|m.get(key).is_some_and(|v|!v.is_null()&&v.as_str()!=Some(""))){return None}
        Some(Model{name:name.into(),bytes})
    }).take(256).collect()
}
pub fn models()->Result<Vec<Model>,String>{models_at(BASE)}
fn models_at(base:&str)->Result<Vec<Model>,String>{
    let data:Value=client(Duration::from_secs(2))?.get(format!("{base}/api/tags"))
        .send().and_then(|r|r.error_for_status()).and_then(|r|r.json())
        .map_err(|_|"Start Ollama locally and install a local model.".to_owned())?;
    Ok(parse_models(&data))
}
pub fn reply_stream(model:&str,messages:&[ChatMessage],tokens:usize,cancel:&AtomicBool,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<String,String>{
    reply_at(BASE,model,messages,tokens,cancel,emit)
}
fn reply_at(base:&str,model:&str,messages:&[ChatMessage],tokens:usize,cancel:&AtomicBool,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<String,String>{
    if cancel.load(Ordering::Acquire){return Err("Ollama generation cancelled.".into())}
    if !local_name(model)||!models_at(base)?.iter().any(|m|m.name==model){return Err("Selected local Ollama model is unavailable.".into())}
    let request=json!({"model":model,"messages":messages.iter().map(|m|json!({"role":m.role,"content":m.content})).collect::<Vec<_>>(),
        "stream":true,"think":false,"keep_alive":"5m","options":{"num_predict":tokens}});
    if cancel.load(Ordering::Acquire){return Err("Ollama generation cancelled.".into())}
    let response=client(Duration::from_secs(120))?.post(format!("{base}/api/chat")).json(&request)
        .send().and_then(|r|r.error_for_status()).map_err(|_|"Local Ollama generation failed.".to_owned())?;
    consume(BufReader::new(response),cancel,emit)
}
fn consume(mut data:impl BufRead,cancel:&AtomicBool,emit:&mut dyn FnMut(&str)->Result<(),String>)->Result<String,String>{
    let mut reply=String::new();
    loop{
        if cancel.load(Ordering::Acquire){return Err("Ollama generation cancelled.".into())}
        let mut line=Vec::new();
        // Streaming output is newline-delimited JSON. Bound individual chunks.
        let read=std::io::Read::take(&mut data,131073).read_until(b'\n',&mut line)
            .map_err(|_|"Local Ollama stream ended unexpectedly.")?;
        if read==0||line.len()>131072{return Err("Incomplete Ollama response.".into())}
        let chunk:Value=serde_json::from_slice(&line).map_err(|_|"Invalid Ollama response.")?;
        if chunk.get("error").is_some(){return Err("Local Ollama returned an error.".into())}
        if let Some(text)=chunk.pointer("/message/content").and_then(Value::as_str).filter(|s|!s.is_empty()){
            if cancel.load(Ordering::Acquire)||reply.len().saturating_add(text.len())>65536{return Err("Ollama generation stopped.".into())}
            emit(text)?;reply.push_str(text);
        }
        if chunk.get("done").and_then(Value::as_bool)==Some(true){return Ok(reply)}
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn local_only_inventory(){
        let digest="a".repeat(64);
        let fixture=json!({"models":[{"name":"qwen3:4b","size":3000000,"digest":digest},{"name":"gpt:cloud","size":4000000,"digest":"a".repeat(64)},{"name":"forwarder:latest","size":3000000,"digest":"a".repeat(64),"remote_host":"https://external.example"}]});
        let found=parse_models(&fixture);assert_eq!(found.len(),1);assert_eq!(found[0].id(),"ollama:qwen3:4b");
        assert!(selected_model("ollama:gpt:cloud").is_none());assert!(selected_model("ollama:https://malicious.test").is_none());
    }
    #[test]fn selected_model_mock_http_stream(){
        use std::{io::{Read,Write},net::TcpListener};
        let server=TcpListener::bind("127.0.0.1:0").unwrap();
        let base=format!("http://{}",server.local_addr().unwrap());
        let worker=std::thread::spawn(move||{
            for request_index in 0..2{
                let (mut socket,_)=server.accept().unwrap();
                socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut bytes=Vec::new();let mut header_end=None;
                loop{
                    let mut buf=[0u8;2048];let n=socket.read(&mut buf).unwrap();if n==0{break;}bytes.extend_from_slice(&buf[..n]);
                    if let Some(i)=bytes.windows(4).position(|w|w==b"\r\n\r\n"){header_end=Some(i+4);let headers=String::from_utf8_lossy(&bytes[..i]);
                        let length=headers.lines().find_map(|line|line.to_ascii_lowercase().strip_prefix("content-length:").map(|v|v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                        if bytes.len()>=i+4+length{break;}
                    }
                }
                let header_end=header_end.unwrap();let headers=String::from_utf8_lossy(&bytes[..header_end]);
                let body=if request_index==0{
                    assert!(headers.starts_with("GET /api/tags"));
                    json!({"models":[{"name":"qwen3:4b","size":3000000,"digest":"a".repeat(64)}]}).to_string()
                }else{
                    assert!(headers.starts_with("POST /api/chat"));
                    let request:Value=serde_json::from_slice(&bytes[header_end..]).unwrap();
                    assert_eq!(request["model"],"qwen3:4b");assert_eq!(request["stream"],true);assert_eq!(request["think"],false);assert_eq!(request["options"]["num_predict"],32);
                    "{\"message\":{\"content\":\"Ciao\"},\"done\":false}\n{\"message\":{\"content\":\" Denis!\"},\"done\":true}\n".into()
                };
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
            }
        });
        let mut spoken=Vec::new();
        let reply=reply_at(&base,"qwen3:4b",&[ChatMessage{role:"user",content:"Salutami.".into()}],32,&AtomicBool::new(false),&mut |part|{spoken.push(part.to_owned());Ok(())}).unwrap();
        assert_eq!(reply,"Ciao Denis!");assert_eq!(spoken,["Ciao"," Denis!"]);worker.join().unwrap();
    }
    #[test]fn streaming_only_spoken_content(){
        let cancel=AtomicBool::new(false);let mut parts=Vec::new();
        let data=br#"{"message":{"content":"Ciao","thinking":"private"},"done":false}
{"message":{"content":"!"},"done":true}
"#;
        let response=consume(std::io::Cursor::new(data),&cancel,&mut |part|{parts.push(part.to_owned());Ok(())});
        assert_eq!(response.unwrap(),"Ciao!");assert_eq!(parts,["Ciao","!"]);
    }
}
