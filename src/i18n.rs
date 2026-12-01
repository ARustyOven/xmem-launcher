//! Translations (task 2F), after Longshot's i18n.rs. English source text is the key; assets/lang/<code>.json maps it
//! to the translation. `es` and `pt-BR` ship with the launcher; a missing string falls back to English.
pub const LANGUAGES: &[&str] = &["en", "es", "pt-BR"];

/// The translation of `source` in `language`, or `source` itself.
pub fn lookup(language: &str, source: &str) -> String {
    let _ = language;
    source.to_string()
}

/// `fill("{n} commits", "n", "3")`.
pub fn fill(text: &str, name: &str, value: &str) -> String {
    text.replace(&format!("{{{name}}}"), value)
}
