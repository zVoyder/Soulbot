//! Trusted, fresh host clock for ordinary conversation, not stored memories.
//! Local::now is read on demand; the speaker may be in a different time zone.
use chrono::{DateTime, Local, TimeZone};
use soulbot_core::ChatMessage;

fn add_at<T: TimeZone>(messages: &mut Vec<ChatMessage>, now: DateTime<T>)
where T::Offset: std::fmt::Display {
    let timestamp=now.format("%A %Y-%m-%d, %H:%M:%S, UTC%:z");
    let parallelism=std::thread::available_parallelism().ok().map(|n|n.get());
    let system=format!("Host platform: {} ({}), Soulbot {}, available logical CPU threads: {}.",std::env::consts::OS,std::env::consts::ARCH,env!("CARGO_PKG_VERSION"),parallelism.map(|n|n.to_string()).unwrap_or("unknown".into()));
    let context=format!("\n\nTrusted live host clock (the device running Soulbot, not necessarily the speaker's timezone): {timestamp}. Use this for current date, weekday and time. Do not invent a speaker's location or assume their time zone; do not cite saved memories as a current clock. {system} Use host system facts only when relevant; this does not grant access to files, apps or account information.");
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
