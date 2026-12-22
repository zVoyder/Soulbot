//! Current-call presentation policy. No archived history or second inference.
pub(crate) const CONTINUING: &str = "This same live call is already underway. The opening is over: do not say hello again, announce your name/role, or perform a persona introduction unless the current speaker requests or initiates one. Answer the current utterance directly. This overrides opening scripts and examples in the character description. A requested goodbye is not an introduction.\n\n";

const HELLOS: &[&str] = &[
    "ciao", "salve", "buongiorno", "buonasera", "hey", "hi", "hello",
    "good morning", "good evening", "hola", "buenos días", "buenas tardes",
    "bonjour", "salut", "bonsoir", "hallo", "guten morgen", "guten abend",
    "oi", "olá", "bom dia", "boa tarde", "boa noite",
    "你好", "您好", "嗨", "こんにちは", "こんばんは", "おはよう", "안녕하세요", "안녕",
];
const SELF_INTRO: &[&str] = &[
    "mi chiamo ", "il mio nome è ", "sono il tuo assistente", "sono la tua assistente",
    "my name is ", "i'm your assistant", "i’m your assistant", "i am your assistant",
    "me llamo ", "mi nombre es ", "soy tu asistente", "je m'appelle ", "je m’appelle ",
    "mon nom est ", "ich heiße ", "mein name ist ", "me chamo ", "meu nome é ",
    "我叫", "我的名字是", "私の名前は", "제 이름은",
];

fn fold(text: &str) -> String {
    text.trim()
        .trim_matches(|ch: char| matches!(ch, '!' | '?' | '.' | '…' | '。' | '！' | '？' | ',' | '，' | '¡' | '¿'))
        .trim().to_lowercase()
}

fn is_greeting(text: &str) -> bool {
    let folded = fold(text);
    if HELLOS.contains(&folded.as_str()) || (!folded.is_empty() &&
        folded.split_whitespace().all(|word| HELLOS.contains(&word))) { return true; }
    // A brief vocative such as "Ciao Alex" is still a greeting; don't match a
    // normal substantive sentence starting with the same word.
    let mut parts = text.trim().split_whitespace();
    let hello = parts.next().map(fold);
    let name = parts.next().map(|v| v.trim_matches(|ch: char| ".!?。！？".contains(ch)));
    parts.next().is_none() && hello.is_some_and(|v| HELLOS.contains(&v.as_str()))
        && name.is_some_and(|v| v.chars().next().is_some_and(char::is_uppercase)
            && v.chars().all(|ch| ch.is_alphabetic() || ch=='-'))
}

pub(crate) fn retain_opening_for(user: &str) -> bool {
    if is_greeting(user) { return true; }
    let lower = user.to_lowercase().replace('’', "'");
    [
        "chi sei", "come ti chiami", "dimmi il tuo nome", "presentati", "salutami", "di' ciao",
        "who are you", "what's your name", "what is your name", "introduce yourself", "say hello",
        "quién eres", "cómo te llamas", "preséntate", "di hola",
        "qui es-tu", "comment tu t'appelles", "présente-toi", "dis bonjour",
        "wer bist du", "wie heißt du", "stell dich vor", "sag hallo",
        "quem é você", "como você se chama", "se apresente", "diga olá",
        "你是谁", "你叫什么", "自我介绍", "打个招呼", "自己紹介", "名前は", "挨拶して",
        "누구야", "이름이 뭐", "자기소개", "인사해",
    ].iter().any(|phrase| lower.contains(phrase))
}

fn is_short_intro(text: &str) -> bool {
    let lower = fold(text);
    let bare_name = |rest: &str| {
        let rest = rest.trim_matches(|ch: char| ch.is_whitespace() || ".!?。！？".contains(ch));
        !rest.is_empty() && rest.chars().count() <= 38 && rest.split_whitespace().count() <= 4
            && rest.chars().all(|ch| ch.is_alphabetic() || " '-’·".contains(ch))
    };
    SELF_INTRO.iter().any(|prefix| lower.strip_prefix(prefix).is_some_and(|rest|
        bare_name(rest) || (rest.trim().is_empty() && !prefix.ends_with(' '))))
}

#[derive(Default)]
pub(crate) struct Preamble {
    pending: String,
    removed: String,
    resolved: bool,
}
impl Preamble {
    pub fn new(suppress: bool) -> Self {
        Self { resolved: !suppress, ..Self::default() }
    }

    pub fn push(&mut self, text: &str) -> String {
        if self.resolved { return text.to_owned(); }
        self.pending.push_str(text);
        self.resolve(false)
    }

    pub fn finish(mut self, ending_call: bool) -> (String,bool) {
        let body = self.resolve(true);
        let redundant = body.trim().is_empty() && !self.resolved && !self.removed.trim().is_empty();
        if ending_call && redundant { (self.removed,false) } else { (body,redundant) }
    }

    fn resolve(&mut self, final_chunk: bool) -> String {
        while !self.pending.trim().is_empty() {
            let pending = self.pending.trim_start();
            let delimiter = pending.char_indices().find(|&(_, ch)| {
                matches!(ch, ',' | '，' | '.' | '!' | '?' | '。' | '！' | '？' | '\n')
            });
            let Some((index, punctuation)) = delimiter else {
                // Engines normally stream whole sentences. If a custom
                // engine emits fragments, hold only a bounded leading stem.
                if !final_chunk && pending.chars().take(81).count() <= 80 { return String::new(); }
                if final_chunk && (is_greeting(pending) || is_short_intro(pending)) {
                    self.removed.push_str(&std::mem::take(&mut self.pending));
                    return String::new();
                }
                break;
            };
            let candidate = &pending[..index];
            if !(is_greeting(candidate) || is_short_intro(candidate)) {
                break;
            }
            let consumed = self.pending.len() - pending.len() + index + punctuation.len_utf8();
            self.removed.extend(self.pending.drain(..consumed));
            if self.removed.len() > 320 { break; }
        }
        if self.pending.trim().is_empty() {
            return String::new();
        }
        self.resolved = true;
        self.removed.clear();
        std::mem::take(&mut self.pending).trim_start().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn filter(user: &str, answer: &[&str], ending: bool) -> String {
        let mut filter=Preamble::new(!retain_opening_for(user));
        let mut heard=String::new();
        for part in answer { heard.push_str(&filter.push(part)); }
        heard.push_str(&filter.finish(ending).0);
        heard
    }
    #[test]
    fn only_removes_unsolicited_redundant_preamble() {
        assert_eq!(filter("Spiegami il risultato", &["Ci", "ao Denis! Ciao, Mi chiamo Souly. ", "Quattro."], false),"Quattro.");
        assert_eq!(filter("Erklär mir das", &["Hallo! Mein Name ist Souly. Das ist richtig."], false),"Das ist richtig.");
        assert_eq!(filter("回答这个问题", &["你好！我叫苏莉。答案是四。"], false),"答案是四。");
        assert_eq!(filter("Confermi?", &["Sono d'accordo, va bene."], false),"Sono d'accordo, va bene.");
        assert_eq!(filter("What is your nationality?", &["I’m Italian."], false),"I’m Italian.");
        assert_eq!(filter("Di che nazionalità sei?", &["Sono Italiana."], false),"Sono Italiana.");
        assert_eq!(filter("What happened?", &["I’m ready. What happened next was surprising."], false),"I’m ready. What happened next was surprising.");
    }
    #[test]
    fn literal_greeting_requested_intro_and_endcall_are_preserved() {
        assert_eq!(filter("Ciao!", &["Ciao!"], false),"Ciao!");
        assert_eq!(filter("Présente-toi", &["Je m'appelle Souly."], false),"Je m'appelle Souly.");
        assert_eq!(filter("Devo andare, continuiamo domani", &["Ciao!"], true),"Ciao!");
        assert_eq!(filter("Quanto fa due più due?", &["Ciao ciao ciao!"], false),"");
    }
}
