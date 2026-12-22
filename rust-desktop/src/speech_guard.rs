// Explicit language is a user constraint; automatic stays multilingual.
// Use scripts only as a last line of defense, not a language detector.
fn han(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af)
}
fn expected(c: char, language: &str) -> bool {
    let code = c as u32;
    match language {
        "zh"|"yue" => han(c),
        "ja" => han(c) || matches!(code, 0x3040..=0x30ff | 0x31f0..=0x31ff | 0xff66..=0xff9f),
        "ko" => han(c) || matches!(code, 0x1100..=0x11ff | 0x3130..=0x318f | 0xac00..=0xd7ff),
        "ru"|"mk" => matches!(code, 0x0400..=0x052f),
        "el" => matches!(code, 0x0370..=0x03ff | 0x1f00..=0x1fff),
        "ar"|"fa" => matches!(code, 0x0600..=0x08ff | 0xfb50..=0xfdff | 0xfe70..=0xfeff),
        "hi" => matches!(code, 0x0900..=0x097f),
        "th" => matches!(code, 0x0e00..=0x0e7f),
        _ => c.is_ascii_alphabetic() || matches!(code, 0x00c0..=0x02af | 0x1e00..=0x1eff),
    }
}
pub fn filter(text:String, language:Option<&str>)->String {
    let Some(language)=language.filter(|l| !matches!(*l,""|"auto")) else {return text};
    let (mut matching, mut conflicting)=(0,0);
    for c in text.chars().filter(|c|c.is_alphabetic()) {
        if expected(c,language){matching+=1;}else{conflicting+=1;}
    }
    // With an explicit language, a foreign-script-only micro-utterance
    // is not valid speech in that language, even when it is a single glyph.
    // Preserve foreign proper names inside otherwise matching speech.
    if (matching==0 && conflicting>0) || (conflicting>=2 && conflicting>matching*4) { String::new() } else { text }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn explicit_italian_preserves_short_and_mixed_speech(){
        for value in ["Sì!", "No", "Eh.", "Ciao 张伟!", "123"]{
            assert_eq!(filter(value.to_owned(),Some("it")),value);
        }
        assert_eq!(filter("谢谢观看".to_owned(),Some("it")),"");
        assert_eq!(filter("啊".to_owned(),Some("it")),"");
    }
    #[test] fn multilingual_is_not_a_chinese_ban(){
        for (text,language) in [("谢谢观看",Some("zh")),("你好，ciao!",None),("你好",Some("yue")),("こんにちは",Some("ja")),("Привет",Some("ru")),("Olá, você",Some("pt"))]{
            assert_eq!(filter(text.to_owned(),language),text);
        }
    }
}
