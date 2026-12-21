#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tier { Fast, Deep }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode { Auto, Fast, Deep }
#[derive(Clone, Debug)]
pub struct Model<'a> {
    pub id: &'a str,
    pub tier: Tier,
    pub installed: bool,
    pub fits_budget: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision<'a> {
    Model { id: &'a str, tier: Tier, fallback: bool },
    Unavailable,
}

pub fn requested_tier(query: &str, mode: Mode, needs_multi_step: bool) -> Tier {
    match mode {
        Mode::Fast => return Tier::Fast,
        Mode::Deep => return Tier::Deep,
        Mode::Auto => {}
    }
    let lower = query.trim().to_lowercase();
    let direct = lower.strip_prefix("per favore ").or_else(||lower.strip_prefix("please ")).unwrap_or(&lower);
    let quick = ["quickly", "quick answer", "in brief", "short answer", "risposta veloce", "risposta breve", "in breve", "velocemente"];
    if quick.iter().any(|&item| direct.strip_prefix(item).map(|rest|rest.chars().next().map(|c|!c.is_alphanumeric()).unwrap_or(true)).unwrap_or(false)) {
        return Tier::Fast;
    }
    let deep = ["think carefully", "think this through", "step by step", "analyze in detail", "analyse in detail", "analizza nel dettaglio", "passo per passo", "ragiona a fondo", "confronta nel dettaglio"];
    let compare = ["compare ", "confronta ", "valuta ", "evaluate ", "analizza ", "analyse ", "analyze "];
    let multiple_clauses = [" and then ", " poi ", " e poi ", " prima ", " trade-offs", " pro e contro", " pros and cons"];
    let likely_multi_step = direct.split_whitespace().count() >= 8
        && compare.iter().any(|prefix| direct.starts_with(prefix))
        && multiple_clauses.iter().any(|part| direct.contains(part));
    if needs_multi_step || likely_multi_step || deep.iter().any(|phrase| direct.contains(phrase)) {
        Tier::Deep
    } else {
        Tier::Fast
    }
}
pub fn route<'a>(requested:Tier, models:&[Model<'a>])->Decision<'a>{
    let find=|tier|models.iter().find(|m|m.tier==tier&&m.installed&&m.fits_budget);
    if let Some(m)=find(requested){return Decision::Model{id:m.id,tier:m.tier,fallback:false};}
    if requested==Tier::Deep {
        if let Some(m)=find(Tier::Fast){return Decision::Model{id:m.id,tier:m.tier,fallback:true};}
    }
    Decision::Unavailable
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn fast_is_default_and_explicit_choice_has_priority(){
        assert_eq!(requested_tier("Come va?",Mode::Auto,false),Tier::Fast);
        assert_eq!(requested_tier("Confronta nel dettaglio tre modelli",Mode::Auto,false),Tier::Deep);
        assert_eq!(requested_tier("In breve, passa in rassegna",Mode::Auto,true),Tier::Fast);
        assert_eq!(requested_tier("Quick answer",Mode::Deep,false),Tier::Deep);
        assert_eq!(requested_tier("Valuta le due opzioni e poi proponi una soluzione migliore",Mode::Auto,false),Tier::Deep);
        assert_eq!(requested_tier("Confronta Roma e Milano",Mode::Auto,false),Tier::Fast);
    }
    #[test]
    fn never_downloads_or_escalates_to_answer_a_quick_turn(){
        let heavy=Model{id:"9b",tier:Tier::Deep,installed:true,fits_budget:false};
        let light=Model{id:"4b",tier:Tier::Fast,installed:true,fits_budget:true};
        assert_eq!(route(Tier::Deep,&[heavy,light]),Decision::Model{id:"4b",tier:Tier::Fast,fallback:true});
        assert_eq!(route(Tier::Fast,&[Model{id:"9b",tier:Tier::Deep,installed:true,fits_budget:true}]),Decision::Unavailable);
    }
}
