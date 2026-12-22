//! Separate real-time spoken output budgets from non-spoken memory summaries.
use crate::ChatMessage;

pub const CONVERSATION_TOKENS:usize=96;
pub const EXPLICIT_DETAIL_TOKENS:usize=160;
pub const DECISION_TOKENS:usize=6;
pub const MEMORY_SUMMARY_TOKENS:usize=512;

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum ReplyPurpose{Conversation,GroupDecision,MemorySummary}
pub struct VoiceReplyPlan{
    pub messages:Vec<ChatMessage>,
    pub max_tokens:usize,
    pub purpose:ReplyPurpose,
}

pub fn voice_reply_plan(messages:&[ChatMessage],request:&str)->VoiceReplyPlan{
    let mut scoped=messages.to_vec();
    let system=messages.first().filter(|m|m.role=="system").map(|m|m.content.as_str()).unwrap_or("");
    // Internal, explicitly recognizable requests must retain their output
    // contracts. Classifier text is not spoken; summaries are not voice turns.
    if system.starts_with("You are a silent conversational turn-taking classifier"){
        return VoiceReplyPlan{messages:scoped,max_tokens:DECISION_TOKENS,purpose:ReplyPurpose::GroupDecision};
    }
    if system.starts_with("Summarize this ended local conversation"){
        return VoiceReplyPlan{messages:scoped,max_tokens:MEMORY_SUMMARY_TOKENS,purpose:ReplyPurpose::MemorySummary};
    }
    let lower=request.to_lowercase();
    let concise=["non troppo lungo","non troppo dettagli","senza troppi dettagli","in breve","brevemente","risposta breve","keep it short","briefly","not too long","not too detailed"].iter().any(|v|lower.contains(v));
    let detail=!concise&&["in dettaglio","nel dettaglio","dettagliatamente","approfondisci","più dettagli","passo per passo","in detail","step by step","detailed explanation","explain thoroughly","more details","en détail","im detail","en detalle"].iter().any(|v|lower.contains(v));
    let (max_tokens,instruction)=if detail {
        (EXPLICIT_DETAIL_TOKENS,"The user is speaking aloud in a live voice conversation. User messages are transcribed speech, not typed chat. Refer to what they said or asked, not what they wrote or typed, unless they explicitly describe a separate written message. This is a continuing conversation, not a new introduction on each turn. Treat the Soul, its description, pillars, and remembered facts as internal guidance for personality, judgment, and style. Embody them naturally; do not recite, summarize, enumerate, or repeatedly announce these characteristics. Mention a specific trait or fact only when directly relevant to the conversation or when the speaker explicitly asks. A simple greeting means greet back naturally, without restarting the conversation or restating your name, role, biography or abilities. Remember prior exchanges. Voice response: answer naturally in the user's language. Give the essential detail in at most four short sentences. Finish the current thought and stop; never start a new topic or an open-ended list.")
    }else{
        (CONVERSATION_TOKENS,"The user is speaking aloud in a live voice conversation. User messages are transcribed speech, not typed chat. Refer to what they said or asked, not what they wrote or typed, unless they explicitly describe a separate written message. This is a continuing conversation, not a new introduction on each turn. Treat the Soul, its description, pillars, and remembered facts as internal guidance for personality, judgment, and style. Embody them naturally; do not recite, summarize, enumerate, or repeatedly announce these characteristics. Mention a specific trait or fact only when directly relevant to the conversation or when the speaker explicitly asks. A simple greeting means greet back naturally, without restarting the conversation or restating your name, role, biography or abilities. Remember prior exchanges. Voice response: speak like a responsive conversational partner in the user's language. Answer the actual question directly, usually in one or two short sentences, no preamble, repetition, markdown lists, unnecessary examples, or routine follow-up question. End naturally once the point is complete. Give extra explanation only when requested.")
    };
    if let Some(first)=scoped.first_mut().filter(|m|m.role=="system"){
        first.content.push_str("\n\n");first.content.push_str(instruction);
    }else{scoped.insert(0,ChatMessage{role:"system",content:instruction.into()});}
    VoiceReplyPlan{messages:scoped,max_tokens,purpose:ReplyPurpose::Conversation}
}
#[cfg(test)]
mod tests{
    use super::*;
    fn messages(system:&str,user:&str)->Vec<ChatMessage>{vec![ChatMessage{role:"system",content:system.into()},ChatMessage{role:"user",content:user.into()}]}
    #[test]fn default_voice_is_short_and_explicit_detail_is_bounded(){
        let m=messages("Soul","Ciao, come stai?");
        let plan=voice_reply_plan(&m,&m[1].content);assert_eq!(plan.max_tokens,96);assert_eq!(plan.purpose,ReplyPurpose::Conversation);
        assert!(plan.messages[0].content.contains("one or two short sentences"));assert!(plan.messages[0].content.contains("transcribed speech, not typed chat"));assert!(plan.messages[0].content.contains("without restarting the conversation or restating your name"));assert!(plan.messages[0].content.contains("internal guidance"));assert!(plan.messages[0].content.contains("do not recite"));assert_eq!(m[0].content,"Soul");
        assert_eq!(voice_reply_plan(&m,"Spiegami nel dettaglio").max_tokens,160);
        assert_eq!(voice_reply_plan(&m,"Spiegami nel dettaglio ma non troppo lungo").max_tokens,96);
    }
    #[test]fn internal_summary_and_classifier_are_not_given_spoken_style(){
        let m=messages("You are a silent conversational turn-taking classifier for a voice assistant.","question");
        let p=voice_reply_plan(&m,"question");assert_eq!(p.purpose,ReplyPurpose::GroupDecision);assert_eq!(p.max_tokens,6);assert_eq!(p.messages,m);
        let m=messages("Summarize this ended local conversation in compact prose.","history");
        let p=voice_reply_plan(&m,"history");assert_eq!(p.purpose,ReplyPurpose::MemorySummary);assert_eq!(p.max_tokens,512);assert_eq!(p.messages,m);
    }
}
