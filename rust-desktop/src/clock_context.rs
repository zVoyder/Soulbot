//! Trusted, fresh host clock for ordinary conversation, not stored memories.
//! Local::now is read on demand; the speaker may be in a different time zone.
use chrono::{DateTime, Local, TimeZone};
use soulbot_core::ChatMessage;

fn app_question(messages:&[ChatMessage])->bool{
    let request=messages.iter().rev().find(|m|m.role=="user").map(|m|m.content.as_str()).unwrap_or("");
    // Read only the current utterance, not quoted memories appended after it.
    let text=request.split("\n\n").next().unwrap_or("").to_lowercase();
    let app=["soulbot","voice studio","compagnon","companion","packages","pacchetti","settings","impostazioni","discord","synthesizer","speech recognition","transcription","trascrizione","modello linguistico","language model","cloud","api key","chiave api","cloned voice","voce clonata","memory","memoria","call","chiamata"];
    let question=["come","dove","quale","cos è","cos'è","cos e","cosa fa","perché","perche","puoi","voglio","how","where","what","which","why","can you","change","configure","cambia","configura","imposta","mostra"];
    text.contains("soulbot")||text.contains("voice studio")||text.contains("packages")||(app.iter().any(|w|text.contains(w))&&question.iter().any(|w|text.contains(w)))||
        (["voce","voice","ricordi","memories"].iter().any(|w|text.contains(w))&&["cambio","change","scelgo","choose","trovo","find","dove","where"].iter().any(|w|text.contains(w)))
}
fn add_at<T: TimeZone>(messages: &mut Vec<ChatMessage>, now: DateTime<T>)
where T::Offset: std::fmt::Display {
    let timestamp=now.format("%A %Y-%m-%d, %H:%M:%S, UTC%:z");
    let parallelism=std::thread::available_parallelism().ok().map(|n|n.get());
    let system=format!("Host platform: {} ({}), Soulbot {}, available logical CPU threads: {}.",std::env::consts::OS,std::env::consts::ARCH,env!("CARGO_PKG_VERSION"),parallelism.map(|n|n.to_string()).unwrap_or("unknown".into()));
    let mut context=format!("\n\nTrusted live host clock (the device running Soulbot, not necessarily the speaker's timezone): {timestamp}. Use this for current date, weekday and time. Do not invent a speaker's location or assume their time zone; do not cite saved memories as a current clock. {system} Use host system facts only when relevant. You are the selected companion running inside Soulbot, a personal voice companion application. Only discuss the app itself when the speaker asks.");
    if app_question(messages){
        context.push_str(" Soulbot help, only as relevant: Talk starts a voice call; Companions configures profile, Soul (personality), language and advanced voice/recognition; Packages searches downloadable local language, ASR and voice models; Voice Studio manages voice references and cloned voices; Memory exposes recent, archived and person notes as Markdown; Settings configures audio and optional cloud text models with private keys and local fallback; Discord hosts a user-owned bot with /join, /leave, /follow and consented voice. For an explicit summary-to-chat request in Discord, a background worker may post only the caller's authorized conversation to the current voice channel's text chat; do not claim delivery before confirmation. Do not recite this context, repeat introductions, claim unrestricted access or invent unsupported actions.");
    }
    if let Some(first)=messages.first_mut().filter(|message|message.role=="system") {
        first.content.push_str(&context);
    } else {
        messages.insert(0,ChatMessage{role:"system",content:context});
    }
}
pub(crate) fn add_clock(messages:&mut Vec<ChatMessage>){add_at(messages,Local::now());}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    #[test]
    fn app_manual_is_only_injected_for_an_app_question(){
        let user=|q:&str|vec![ChatMessage{role:"user",content:q.into()}];
        assert!(!app_question(&user("Come stai oggi?")));
        assert!(app_question(&user("Come cambio la voce?")));
        assert!(app_question(&user("What is Soulbot?")));
        assert!(!app_question(&user("ciao\n\nPrevious memory: Soulbot settings")));
    }
    #[test]
    fn clock_contains_day_date_local_time_and_offset_without_replacing_prompt() {
        let now=FixedOffset::east_opt(3600).unwrap().with_ymd_and_hms(2026,12,22,10,35,17).unwrap();
        let mut messages=vec![ChatMessage{role:"system",content:"Opening in Italian".into()},ChatMessage{role:"user",content:"Che ore sono?".into()}];
        add_at(&mut messages,now);
        assert!(messages[0].content.starts_with("Opening in Italian"));
        assert!(messages[0].content.contains("Tuesday 2026-12-22, 10:35:17, UTC+01:00"));
        assert!(messages[0].content.contains("not necessarily the speaker's timezone"));
        assert_eq!(messages[1].content,"Che ore sono?");
    }
}
