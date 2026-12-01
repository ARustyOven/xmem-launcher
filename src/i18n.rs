//! Translations (task 2F), after Longshot's i18n.rs. English source text is the key; assets/lang/<code>.json maps it
//! to the translation. `es` and `pt-BR` ship with the launcher; a missing string falls back to English.
pub const LANGUAGES: &[&str] = &["en", "es", "pt-BR"];

use std::collections::HashMap;
use std::sync::OnceLock;

fn table(language: &str) -> Option<&'static HashMap<String, String>> {
    static ES: OnceLock<HashMap<String, String>> = OnceLock::new();
    static PT_BR: OnceLock<HashMap<String, String>> = OnceLock::new();
    let (slot, contents) = match language {
        "es" => (&ES, include_str!("../assets/lang/es.json")),
        "pt-BR" => (&PT_BR, include_str!("../assets/lang/pt-BR.json")),
        _ => return None,
    };
    Some(
        slot.get_or_init(|| {
            serde_json::from_str(contents).expect("valid bundled translation table")
        }),
    )
}

/// The translation of `source` in `language`, or `source` itself.
pub fn lookup(language: &str, source: &str) -> String {
    table(language)
        .and_then(|translations| translations.get(source))
        .cloned()
        .unwrap_or_else(|| source.to_string())
}

/// The locale selected by the operating system, reduced to a supported language.
pub fn detect() -> String {
    language_from_locale(sys_locale::get_locale().as_deref().unwrap_or(""))
}

fn language_from_locale(locale: &str) -> String {
    let locale = locale.to_ascii_lowercase();
    if locale.starts_with("es") {
        "es".into()
    } else if locale.starts_with("pt") {
        "pt-BR".into()
    } else {
        "en".into()
    }
}

/// Use the saved preference when present; otherwise follow the system locale.
pub fn initial(prefs_language: Option<&str>) -> String {
    match prefs_language {
        Some(language) if LANGUAGES.contains(&language) => language.to_owned(),
        _ => detect(),
    }
}

/// `fill("{n} commits", "n", "3")`.
pub fn fill(text: &str, name: &str, value: &str) -> String {
    text.replace(&format!("{{{name}}}"), value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_tables_parse_and_values_are_nonempty() {
        for language in ["es", "pt-BR"] {
            let translations = table(language).unwrap();
            assert!(!translations.is_empty());
            assert!(
                translations
                    .iter()
                    .all(|(key, value)| !key.is_empty() && !value.trim().is_empty())
            );
        }
    }

    #[test]
    fn placeholders_are_preserved() {
        fn placeholders(text: &str) -> Vec<String> {
            let mut values = Vec::new();
            let mut rest = text;
            while let Some(start) = rest.find('{') {
                let tail = &rest[start..];
                let Some(end) = tail.find('}') else { break };
                values.push(tail[..=end].to_owned());
                rest = &tail[end + 1..];
            }
            values.sort_unstable();
            values
        }
        for language in ["es", "pt-BR"] {
            let translations = table(language).unwrap();
            for (source, translated) in translations {
                assert_eq!(
                    placeholders(source),
                    placeholders(translated),
                    "{language}: {source}"
                );
            }
        }
    }

    #[test]
    fn lookup_falls_back_for_english_unknown_languages_and_missing_keys() {
        assert_eq!(lookup("en", "Hello"), "Hello");
        assert_eq!(lookup("unsupported", "Hello"), "Hello");
        assert_eq!(lookup("es", "not in the table"), "not in the table");
    }

    #[test]
    fn locale_mapping_is_pure_and_initial_prefers_a_supported_preference() {
        assert_eq!(language_from_locale("es_UY.UTF-8"), "es");
        assert_eq!(language_from_locale("pt_BR"), "pt-BR");
        assert_eq!(language_from_locale("pt-PT"), "pt-BR");
        assert_eq!(language_from_locale("fr_FR"), "en");
        assert_eq!(initial(Some("es")), "es");
        assert_eq!(initial(Some("invalid")), detect());
    }

    #[test]
    #[ignore = "run after all wave 2 screens land"]
    fn missing_translations() {
        let ui = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
        for language in ["es", "pt-BR"] {
            let translations = table(language).unwrap();
            let mut missing = Vec::new();
            for entry in std::fs::read_dir(&ui).unwrap().flatten() {
                if entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "slint")
                {
                    let source = std::fs::read_to_string(entry.path()).unwrap();
                    let mut rest = source.as_str();
                    while let Some(start) = rest.find("Locale.t(\"") {
                        rest = &rest[start + "Locale.t(\"".len()..];
                        let Some(end) = rest.find('"') else { break };
                        let key = &rest[..end];
                        if !translations.contains_key(key) {
                            missing.push(key.to_owned());
                        }
                        rest = &rest[end + 1..];
                    }
                }
            }
            missing.sort_unstable();
            missing.dedup();
            println!("{language} missing keys: {missing:?}");
        }
    }
}
