//! Presentation-only, contextual ASR refinement. Never used as an action,
//! identity claim, or memory evidence without the original spoken turn.
pub const PREFIX:&str="SOULBOT_TRANSCRIPT ";
pub const POLICY:&str="For the current voice turn, after the required CONTINUE or END_CALL control line and before the spoken answer, output exactly one line starting SOULBOT_TRANSCRIPT followed by a space and a single JSON string with the lightly corrected latest utterance, or null when no confident correction is necessary. Preserve original language, intent, negations, numbers, names and uncertainty. Use the preceding authorized conversation to disambiguate likely ASR mistakes and remove obvious disfluencies, but never invent missing information, add a request, combine other speakers, translate, or answer in this field. Do not copy previous utterances. For very short, ambiguous, or incomplete utterances keep the original (null). This field is for display, not speech. On the next line give only your normal natural spoken answer.";
const LIMIT:usize=32_768;

pub struct CorrectionStream {
    line:String, decided:bool, discard:bool, correction:Option<String>,
}
impl CorrectionStream {
    pub fn new()->Self{Self{line:String::new(),decided:false,discard:false,correction:None}}
    pub fn take(&mut self)->Option<String>{self.correction.take()}
    pub fn push(&mut self,delta:&str,raw:&str)->String{
        if self.decided{return delta.to_owned();}
        for (i,ch) in delta.char_indices(){
            if ch=='\n'{
                let line=self.line.trim_end_matches('\r');
                if let Some(value)=line.strip_prefix(PREFIX){
                    if !self.discard{
                        if let Ok(Some(value))=serde_json::from_str::<Option<String>>(value){
                            self.correction=validated(raw,&value);
                        }
                    }
                    self.line.clear();self.decided=true;return delta[i+1..].into();
                }
                if self.discard||(!line.is_empty()&&PREFIX.starts_with(line)){
                    self.line.clear();self.decided=true;return delta[i+1..].into();
                }
                self.decided=true;let mut result=std::mem::take(&mut self.line);result.push_str(&delta[i..]);return result;
            }
            if self.discard{continue;}
            if self.line.len()+ch.len_utf8()>LIMIT{self.line.clear();self.discard=true;continue;}
            self.line.push(ch);
            if !PREFIX.starts_with(&self.line)&&!self.line.starts_with(PREFIX){
                self.decided=true;let mut result=std::mem::take(&mut self.line);result.push_str(&delta[i+ch.len_utf8()..]);return result;
            }
        }
        String::new()
    }
    pub fn finish(self)->String{
        if self.discard||self.line.starts_with(PREFIX)||PREFIX.starts_with(&self.line){String::new()}else{self.line}
    }
}
fn words(v:&str)->Vec<String>{v.to_lowercase().split(|c:char|!c.is_alphanumeric()).filter(|w|!w.is_empty()).map(str::to_owned).collect()}
fn numbers(v:&str)->Vec<&str>{v.split(|c:char|!c.is_ascii_digit()).filter(|w|!w.is_empty()).collect()}
fn validated(raw:&str,candidate:&str)->Option<String>{
    let value=candidate.trim();
    if value==raw.trim()||value.is_empty()||value.len()>8000||value.chars().any(|c|c.is_control())||value.contains('<')||value.contains('>')||value.contains("SOULBOT_TRANSCRIPT")||value.contains("END_CALL"){return None;}
    let w=words(raw);let corrected=words(value);
    if w.len()<3||corrected.len()<2||corrected.len()>w.len()+3||corrected.len()*2<w.len()||numbers(raw)!=numbers(value){return None;}
    let negations=["no","non","not","never","mai","nessuno","nobody","without","senza","niente","nothing"];
    for term in negations{if w.iter().any(|s|s==term)!=corrected.iter().any(|s|s==term){return None;}}
    // Require meaningful lexical overlap. Contextual repairs need not be
    // literal, but wholly novel text is not a reliable caption.
    let overlap=corrected.iter().filter(|s|w.contains(s)).count();
    if overlap*2<corrected.len(){return None;}
    Some(value.to_owned())
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn chunked_header_never_reaches_tts(){
        let raw="mi puoi dare il meta di uor uick";
        let wire="SOULBOT_TRANSCRIPT \"Mi puoi dare il meta di Warwick?\"\nCerto, ecco la build.";
        for at in wire.char_indices().map(|(i,_)|i).chain(std::iter::once(wire.len())){
            let mut parser=CorrectionStream::new();let mut reply=parser.push(&wire[..at],raw);
            reply.push_str(&parser.push(&wire[at..],raw));assert_eq!(parser.take().as_deref(),Some("Mi puoi dare il meta di Warwick?"));
            reply.push_str(&parser.finish());assert_eq!(reply,"Certo, ecco la build.");
        }
    }
    #[test]fn failures_keep_original_and_hide_metadata(){
        for header in ["null","\"Compra 29 oggetti.\"","\"Si deve fare.\"","\"Non mi va di comprare 7\"","oops"]{
            let mut parser=CorrectionStream::new();assert_eq!(parser.push(&format!("{PREFIX}{header}\nVa bene."),"non mi va di comprare 3"),"Va bene.");assert!(parser.take().is_none());
        }
        let mut p=CorrectionStream::new();assert!(p.push("SOULBOT_TRANSCRIPT \"unfinished","un testo originale").is_empty());assert!(p.finish().is_empty());
        let mut p=CorrectionStream::new();assert_eq!(p.push("Ciao, resto qua.","ciao"),"Ciao, resto qua.");assert!(p.take().is_none());
    }
    #[test]fn short_speech_and_redaction_remain_unchanged(){assert!(validated("no","Sì, per favore.").is_none());assert!(validated("mi chiamo Denis oggi","Mi chiamo <owner> oggi.").is_none());}
}
