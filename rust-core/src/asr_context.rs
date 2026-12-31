//! Bounded optional soft vocabulary conditioning for local speech recognition.
//! These are display labels, not asserted identities or instructions.
pub fn name_hints(names:impl IntoIterator<Item=String>)->Vec<String>{
    let mut hints=Vec::<String>::new();
    for raw in names{
        let text=raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty()||text.chars().count()>40||text.split_whitespace().count()>3||
            !text.chars().any(char::is_alphabetic)||!text.chars().all(|c|c.is_alphabetic()||c.is_whitespace()||matches!(c,'-'|'\''|'’')){
            continue;
        }
        if !hints.iter().any(|name|name.to_lowercase()==text.to_lowercase()){hints.push(text);}
        if hints.len()>=8{break;}
    }
    hints
}
pub fn prompt(hints:&[String])->Option<String>{
    let labels=name_hints(hints.iter().cloned());
    (!labels.is_empty()).then(||labels.join(", "))
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn hints_are_bounded_and_prompt_data_not_commands(){
        let hints=name_hints(["Souly Rossi","Denis","denis","Luca","@everyone","<script>","bad123","a b c d","Élodie"].map(str::to_owned));
        assert_eq!(hints,["Souly Rossi","Denis","Luca","Élodie"]);
        assert_eq!(prompt(&hints).as_deref(),Some("Souly Rossi, Denis, Luca, Élodie"));
    }
}
