//! The window: makes it, builds the shared `AppContext`, lets every view install itself, and runs.
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context, Result};
use launcher_ui::{AppWindow, Locale, Page, Shell};
use slint::{Color, ComponentHandle};

use crate::events::EventSink;
use crate::jobs::Jobs;
use crate::paths::{self, Paths};
use crate::prefs::Prefs;
use crate::profiles::{Profile, ProfileStore};
use crate::settings::Catalog;
use crate::{desktop, ui_events, views};

/// What every view gets. Lives on the UI thread; `jobs` and `sink` are what job threads get.
pub struct AppContext {
    pub paths: Paths,
    pub prefs: RefCell<Prefs>,
    pub catalog: Catalog,
    pub jobs: Arc<Jobs>,
    pub sink: EventSink,
    pub window: slint::Weak<AppWindow>,
}

impl AppContext {
    pub fn save_prefs(&self) -> Result<()> {
        self.prefs.borrow().save(&self.paths)
    }

    pub fn profiles(&self) -> ProfileStore<'_> {
        ProfileStore { paths: &self.paths }
    }

    /// The profile in prefs, or the default one (created as "Player 1" when there is none).
    pub fn active_profile(&self) -> Result<Profile> {
        let store = self.profiles();
        let id = self.prefs.borrow().active_profile.clone();
        match id {
            Some(id) => store.load(&id).or_else(|_| store.ensure_default()),
            None => store.ensure_default(),
        }
    }

    pub fn navigate(&self, page: Page) {
        if let Some(window) = self.window.upgrade() {
            window.global::<Shell>().set_page(page);
        }
    }

    /// Puts the active profile's name and colour in the header.
    pub fn show_profile(&self, profile: &Profile) {
        if let Some(window) = self.window.upgrade() {
            let shell = window.global::<Shell>();
            shell.set_profile_name(profile.name.clone().into());
            shell.set_profile_colour(
                parse_colour(&profile.colour).unwrap_or(Color::from_rgb_u8(0xff, 0x3d, 0x9a)),
            );
        }
    }
}

/// `#rrggbb`.
pub fn parse_colour(text: &str) -> Option<Color> {
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    Some(Color::from_rgb_u8((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

pub fn run(software_renderer: bool) -> Result<()> {
    if software_renderer {
        // SAFETY: before any thread is started.
        unsafe { std::env::set_var("SLINT_BACKEND", "winit-software") };
    }
    let paths = paths::current()?;
    let Some(_lock) = desktop::lock(&paths)? else {
        eprintln!("xmem Launcher is already running.");
        return Ok(());
    };
    let prefs = Prefs::load_or_default(&paths);
    let needs_setup =
        !prefs.set_up || paths::needs_install_choice(&paths, &|n| std::env::var_os(n));
    let window = AppWindow::new().context("make the launcher window")?;

    let locale = window.global::<Locale>();
    locale.set_language(prefs.language.clone().unwrap_or_default().into());
    locale.on_lookup(|language, source| crate::i18n::lookup(&language, &source).into());
    locale.on_fill(|text, name, value| crate::i18n::fill(&text, &name, &value).into());

    let ctx = Rc::new(AppContext {
        paths,
        prefs: RefCell::new(prefs),
        catalog: Catalog::builtin()?,
        jobs: Jobs::new(),
        sink: ui_events::sink(),
        window: window.as_weak(),
    });

    let weak = window.as_weak();
    window.global::<Shell>().on_navigate(move |page: Page| {
        if let Some(window) = weak.upgrade() {
            window.global::<Shell>().set_page(page);
        }
    });
    match ctx.active_profile() {
        Ok(profile) => ctx.show_profile(&profile),
        Err(e) => eprintln!("no profile: {e:#}"),
    }

    views::setup::install(&window, &ctx);
    views::home::install(&window, &ctx);
    views::launch::install(&window, &ctx);
    views::settings::install(&window, &ctx);
    views::storage::install(&window, &ctx);
    views::profiles::install(&window, &ctx);
    views::logs::install(&window, &ctx);

    window
        .global::<Shell>()
        .set_page(if needs_setup { Page::Setup } else { Page::Home });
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

#[cfg(test)]
mod tests {
    #[test]
    fn colours() {
        assert_eq!(
            super::parse_colour("#ff3d9a").map(|c| (c.red(), c.green(), c.blue())),
            Some((0xff, 0x3d, 0x9a))
        );
        assert_eq!(super::parse_colour("ff3d9a"), None);
        assert_eq!(super::parse_colour("#ff3d9"), None);
    }
}
