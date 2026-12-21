//! Corrector ortográfico sin conexión, con diccionarios Hunspell incluidos
//! en `dicts/` (ver `dicts/README.md` para fuentes y licencias). Cada
//! diccionario se analiza la primera vez que se usa su idioma y queda en
//! memoria; los demás no se cargan.
use std::{
    collections::BTreeSet,
    ops::Range,
    sync::{Arc, Mutex, OnceLock},
};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Lang {
    #[default]
    Es,
    En,
    Ca,
    Eu,
    Fr,
    De,
}
impl Lang {
    pub const ALL: [Lang; 6] = [Lang::Es, Lang::En, Lang::Ca, Lang::Eu, Lang::Fr, Lang::De];
    pub fn code(self) -> &'static str {
        match self {
            Lang::Es => "es",
            Lang::En => "en",
            Lang::Ca => "ca",
            Lang::Eu => "eu",
            Lang::Fr => "fr",
            Lang::De => "de",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Lang::Es => "Español",
            Lang::En => "English",
            Lang::Ca => "Català",
            Lang::Eu => "Euskara",
            Lang::Fr => "Français",
            Lang::De => "Deutsch",
        }
    }
    pub fn from_code(code: &str) -> Option<Lang> {
        Lang::ALL.into_iter().find(|lang| lang.code() == code)
    }
    fn files(self) -> (&'static str, &'static str) {
        match self {
            Lang::Es => (
                include_str!("../dicts/es.aff"),
                include_str!("../dicts/es.dic"),
            ),
            Lang::En => (
                include_str!("../dicts/en.aff"),
                include_str!("../dicts/en.dic"),
            ),
            Lang::Ca => (
                include_str!("../dicts/ca.aff"),
                include_str!("../dicts/ca.dic"),
            ),
            Lang::Eu => (
                include_str!("../dicts/eu.aff"),
                include_str!("../dicts/eu.dic"),
            ),
            Lang::Fr => (
                include_str!("../dicts/fr.aff"),
                include_str!("../dicts/fr.dic"),
            ),
            Lang::De => (
                include_str!("../dicts/de.aff"),
                include_str!("../dicts/de.dic"),
            ),
        }
    }
    fn index(self) -> usize {
        Lang::ALL.iter().position(|l| *l == self).unwrap()
    }
}

type Dict = spellbook::Dictionary;
fn dictionary(lang: Lang) -> Option<Arc<Dict>> {
    static CACHE: OnceLock<Mutex<[Option<Arc<Dict>>; 6]>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(Default::default()));
    let mut cache = cache.lock().ok()?;
    if cache[lang.index()].is_none() {
        let (aff, dic) = lang.files();
        cache[lang.index()] = Dict::new(aff, dic).ok().map(Arc::new);
    }
    cache[lang.index()].clone()
}

/// ¿La palabra está bien escrita en ese idioma? Se aceptan también las
/// variantes con la primera letra en mayúscula y el posesivo inglés `'s`.
pub fn check(lang: Lang, word: &str) -> bool {
    let Some(dict) = dictionary(lang) else {
        return true; // Sin diccionario no se marca nada.
    };
    if dict.check(word) {
        return true;
    }
    let lower = word.to_lowercase();
    if lower != word && dict.check(&lower) {
        return true;
    }
    if let Some(stem) = word.strip_suffix("'s").or_else(|| word.strip_suffix("’s")) {
        return dict.check(stem) || dict.check(&stem.to_lowercase());
    }
    false
}

/// Sugerencias de corrección, como mucho `limit`, sin repetir.
pub fn suggest(lang: Lang, word: &str, limit: usize) -> Vec<String> {
    let Some(dict) = dictionary(lang) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    dict.suggest(word, &mut out);
    if out.is_empty() && word.chars().next().is_some_and(char::is_uppercase) {
        dict.suggest(&word.to_lowercase(), &mut out);
        for suggestion in &mut out {
            let mut chars = suggestion.chars();
            if let Some(first) = chars.next() {
                *suggestion = first.to_uppercase().collect::<String>() + chars.as_str();
            }
        }
    }
    let mut seen = BTreeSet::new();
    out.retain(|s| s != word && seen.insert(s.clone()));
    out.truncate(limit);
    out
}

/// Palabras del texto con su rango en caracteres Unicode. Admite apóstrofos
/// y guiones internos (`l'amic`, `don't`, `bien-être`) y deja fuera números,
/// siglas en mayúsculas, direcciones y palabras de una letra.
pub fn words(text: &str) -> Vec<(Range<usize>, &str)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].1.is_alphabetic() {
            i += 1;
            continue;
        }
        let start = i;
        let mut end = i;
        while end < chars.len() {
            let c = chars[end].1;
            if c.is_alphabetic() {
                end += 1;
            } else if matches!(c, '\'' | '’' | '-')
                && end + 1 < chars.len()
                && chars[end + 1].1.is_alphabetic()
                && end > start
            {
                end += 1;
            } else {
                break;
            }
        }
        let byte_start = chars[start].0;
        let byte_end = chars.get(end).map_or(text.len(), |c| c.0);
        let word = &text[byte_start..byte_end];
        // Fuera: siglas (ONU, PDF), letras sueltas y trozos de correo o URL.
        let acronym = word.chars().count() > 1
            && word
                .chars()
                .all(|c| !c.is_alphabetic() || c.is_uppercase());
        let glued = (start > 0 && matches!(chars[start - 1].1, '@' | '/' | '.' | '_'))
            || (end < chars.len() && matches!(chars[end].1, '@' | '/'));
        if word.chars().count() > 1 && !acronym && !glued {
            out.push((start..end, word));
        }
        i = end.max(i + 1);
    }
    out
}

/// Rangos (en caracteres) de las palabras mal escritas, sin contar las
/// ignoradas en este documento.
pub fn misspellings(
    text: &str,
    lang: Lang,
    ignored: &BTreeSet<String>,
) -> Vec<(Range<usize>, String)> {
    words(text)
        .into_iter()
        .filter(|(_, word)| !ignored.contains(*word) && !check(lang, word))
        .map(|(range, word)| (range, word.to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idiomas_disponibles() {
        // Una palabra segura y una inventada por idioma.
        for (lang, good) in [
            (Lang::Es, "examen"),
            (Lang::En, "hello"),
            (Lang::Ca, "gràcies"),
            (Lang::Eu, "kaixo"),
            (Lang::Fr, "bonjour"),
            (Lang::De, "danke"),
        ] {
            assert!(check(lang, good), "{}: {good}", lang.code());
            assert!(!check(lang, "zxqwkj"), "{}", lang.code());
        }
        assert_eq!(Lang::from_code("ca"), Some(Lang::Ca));
        assert_eq!(Lang::from_code("xx"), None);
    }
    #[test]
    fn detecta_y_sugiere() {
        let ignored = BTreeSet::new();
        let bad = misspellings("El exámen de catalán es mañanaa", Lang::Es, &ignored);
        let found: Vec<&str> = bad.iter().map(|(_, w)| w.as_str()).collect();
        assert!(found.contains(&"mañanaa"), "{found:?}");
        let suggestions = suggest(Lang::Es, "mañanaa", 5);
        assert!(
            suggestions.iter().any(|s| s == "mañana"),
            "{suggestions:?}"
        );
        // Ignorar una palabra la saca del aviso.
        let ignored: BTreeSet<String> = ["mañanaa".to_string()].into();
        assert!(
            misspellings("mañanaa", Lang::Es, &ignored).is_empty()
        );
    }
    #[test]
    fn tokeniza_apostrofos_y_siglas() {
        let text = "L'amic de l'ONU no ve, don't worry, escríbeme a hugo@example.org";
        let found: Vec<&str> = words(text).into_iter().map(|(_, w)| w).collect();
        assert!(found.contains(&"L'amic"), "{found:?}");
        assert!(found.contains(&"don't"), "{found:?}");
        assert!(!found.contains(&"ONU"), "{found:?}");
        assert!(!found.contains(&"example"), "{found:?}");
    }
}
