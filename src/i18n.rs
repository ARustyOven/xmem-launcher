//! Translations, after Longshot's i18n.rs. English source text is the key; assets/lang/<code>.json maps it
//! to the translation. `es` and `pt-BR` ship with the launcher; a missing string falls back to English.
pub const LANGUAGES: &[&str] = &["en", "es", "pt-BR"];

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

thread_local! {
    static ACTIVE_LANGUAGE: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Set the process-wide UI language used by Rust-built messages.
pub fn set_language(language: &str) {
    ACTIVE_LANGUAGE.with(|active| *active.borrow_mut() = language.to_owned());
}

fn active_language() -> String {
    ACTIVE_LANGUAGE.with(|active| {
        let language = active.borrow();
        if language.is_empty() {
            "en".to_owned()
        } else {
            language.clone()
        }
    })
}

/// Translate an English source string using the active UI language.
pub fn t(source: &str) -> String {
    lookup(&active_language(), source)
}

/// Translate a template and fill its named placeholders.
pub fn tf(template: &str, values: &[(&str, &str)]) -> String {
    values
        .iter()
        .fold(t(template), |text, (name, value)| fill(&text, name, value))
}

/// A compact relative timestamp, localised through the same source-key table as the UI.
pub fn relative_time(epoch_seconds: i64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let elapsed = now.saturating_sub(epoch_seconds).max(0) as u64;
    relative_time_elapsed(elapsed)
}

fn relative_time_elapsed(elapsed: u64) -> String {
    let (template, amount) = if elapsed < 60 {
        ("just now", 0)
    } else if elapsed < 3_600 {
        (
            if elapsed / 60 == 1 {
                "{n} minute ago"
            } else {
                "{n} minutes ago"
            },
            elapsed / 60,
        )
    } else if elapsed < 86_400 {
        (
            if elapsed / 3_600 == 1 {
                "{n} hour ago"
            } else {
                "{n} hours ago"
            },
            elapsed / 3_600,
        )
    } else if elapsed < 2_592_000 {
        (
            if elapsed / 86_400 == 1 {
                "{n} day ago"
            } else {
                "{n} days ago"
            },
            elapsed / 86_400,
        )
    } else {
        ("{n} months ago", elapsed / 2_592_000)
    };
    if amount == 0 {
        t(template)
    } else {
        tf(template, &[("n", &amount.to_string())])
    }
}

/// Human-readable byte size using translated units and source templates.
pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        return tf("{n} B", &[("n", &bytes.to_string())]);
    }
    let mut value = bytes as f64;
    for unit in ["KB", "MB", "GB", "TB"] {
        value /= 1024.0;
        if value < 1024.0 {
            return tf(
                "{n} {unit}",
                &[("n", &format!("{value:.1}")), ("unit", unit)],
            );
        }
    }
    tf("{n} PiB", &[("n", &format!("{value:.1}"))])
}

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
    let language = match prefs_language {
        Some(language) if LANGUAGES.contains(&language) => language.to_owned(),
        _ => detect(),
    };
    set_language(&language);
    language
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
    fn active_translation_and_formatters_use_the_selected_language() {
        set_language("es");
        assert_eq!(t("just now"), "ahora mismo");
        assert_eq!(tf("{n} minutes ago", &[("n", "3")]), "hace 3 minutos");
        assert_eq!(format_bytes(0), "0 B");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        assert_eq!(relative_time(now), "ahora mismo");
        set_language("en");
    }

    #[test]
    fn relative_time_uses_singular_units_in_all_languages() {
        for (language, expected) in [
            ("en", ["1 minute ago", "1 hour ago", "1 day ago"]),
            ("es", ["hace 1 minuto", "hace 1 hora", "hace 1 día"]),
            ("pt-BR", ["há 1 minuto", "há 1 hora", "há 1 dia"]),
        ] {
            set_language(language);
            assert_eq!(relative_time_elapsed(60), expected[0]);
            assert_eq!(relative_time_elapsed(3_600), expected[1]);
            assert_eq!(relative_time_elapsed(86_400), expected[2]);
        }
        set_language("en");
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
    #[ignore = "slow: scans every .slint and .rs file; CI runs it"]
    fn missing_translations() {
        let ui = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
        for language in ["es", "pt-BR"] {
            let translations = table(language).unwrap();
            let mut missing = Vec::new();
            for entry in std::fs::read_dir(&ui).unwrap().flatten() {
                // The component gallery is a developer screen, never shown to players.
                if entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "slint")
                    && entry.file_name() != "gallery.slint"
                {
                    let source = std::fs::read_to_string(entry.path()).unwrap();
                    let mut rest = source.as_str();
                    while let Some(start) = rest.find("Locale.t(\"") {
                        rest = &rest[start + "Locale.t(\"".len()..];
                        let Some(end) = rest.find('"') else { break };
                        let key = &rest[..end];
                        if !key.is_empty() && !translations.contains_key(key) {
                            missing.push(key.to_owned());
                        }
                        rest = &rest[end + 1..];
                    }
                    // Widgets translate these properties themselves (`Locale.t(root.title)`), so their plain string
                    // literals, ternaries included, need translations too.
                    for line in source.lines() {
                        for property in WIDGET_TEXT {
                            let mut from = line;
                            while let Some(start) = from.find(property) {
                                let value = &from[start + property.len()..];
                                let value = &value[..value.find(';').unwrap_or(value.len())];
                                missing.extend(
                                    quoted(value)
                                        .into_iter()
                                        .filter(|key| !translations.contains_key(*key))
                                        .map(str::to_owned),
                                );
                                from = &from[start + property.len()..];
                            }
                        }
                    }
                }
            }
            let rust = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
            for entry in walkdir(&rust) {
                let source = std::fs::read_to_string(entry).unwrap();
                for marker in [
                    "i18n::t(\"",
                    "i18n::tf(\"",
                    "shared(\"",
                    "player_message(\"",
                ] {
                    let mut rest = source.as_str();
                    while let Some(start) = rest.find(marker) {
                        rest = &rest[start + marker.len()..];
                        let Some(end) = rest.find('"') else { break };
                        let key = &rest[..end];
                        if !key.is_empty() && !translations.contains_key(key) {
                            missing.push(key.to_owned());
                        }
                        rest = &rest[end + 1..];
                    }
                }
            }
            missing.sort_unstable();
            missing.dedup();
            println!("{language} missing keys: {missing:?}");
            assert!(
                missing.is_empty(),
                "{language} is missing translations: {missing:?}"
            );
        }
    }

    /// Properties whose text a widget passes through `Locale.t` (CardRow, Action, Toggle, the scaffolds…).
    const WIDGET_TEXT: [&str; 8] = [
        " title: ",
        " help: ",
        " label: ",
        " subtitle: ",
        " message: ",
        " warn-note: ",
        " detail: ",
        " warn-detail: ",
    ];

    /// The non-empty string literals in a Slint expression that hold words (not `"%"` or `"x"` glue).
    fn quoted(expression: &str) -> Vec<&str> {
        expression
            .split('"')
            .skip(1)
            .step_by(2)
            .filter(|text| text.chars().filter(|c| c.is_alphabetic()).count() > 1)
            // `Locale.fill`'s placeholder names ("tag", "sha") are not shown.
            .filter(|text| !text.chars().all(|c| c.is_ascii_lowercase()))
            .collect()
    }

    fn walkdir(root: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut files = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(path) = pending.pop() {
            for entry in std::fs::read_dir(path).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    files.push(path);
                }
            }
        }
        files
    }
}
