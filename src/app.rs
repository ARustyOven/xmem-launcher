//! The window: makes it, wires the Slint globals to Rust, and moves job events onto the UI thread.
use anyhow::{Context, Result};
use launcher_ui::{AppWindow, Locale, Page, Shell};
use slint::ComponentHandle;

use crate::paths;
use crate::prefs::Prefs;
use crate::settings::Catalog;

pub fn run(software_renderer: bool) -> Result<()> {
    if software_renderer {
        // SAFETY: before any thread is started.
        unsafe { std::env::set_var("SLINT_BACKEND", "winit-software") };
    }
    let paths = paths::current()?;
    let prefs = Prefs::load(&paths)?;
    let window = AppWindow::new().context("make the launcher window")?;

    let locale = window.global::<Locale>();
    locale.set_language(prefs.language.clone().unwrap_or_default().into());
    locale.on_lookup(|language, source| crate::i18n::lookup(&language, &source).into());
    locale.on_fill(|text, name, value| crate::i18n::fill(&text, &name, &value).into());

    let shell = window.global::<Shell>();
    shell.set_profile_name("Default".into());
    let weak = window.as_weak();
    shell.on_navigate(move |page: Page| {
        if let Some(window) = weak.upgrade() {
            window.global::<Shell>().set_page(page);
        }
    });

    window.run().context("run the launcher window")
}

/// `--self-check`: everything the launcher loads at start, without a window.
pub fn self_check() -> Result<()> {
    let paths = paths::current()?;
    Prefs::load(&paths)?;
    Catalog::builtin()?;
    println!("xmem-launcher {} ok", env!("CARGO_PKG_VERSION"));
    Ok(())
}
