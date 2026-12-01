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
    let _ctx = build(&window, paths, prefs)?;
    crate::controller::start(window.as_weak());
    window
        .global::<Shell>()
        .set_page(if needs_setup { Page::Setup } else { Page::Home });
    window.run().context("run the launcher window")
}

/// Everything the window needs before it shows: Locale, the context, the header, every view's `install`.
fn build(window: &AppWindow, paths: Paths, prefs: Prefs) -> Result<Rc<AppContext>> {
    let locale = window.global::<Locale>();
    locale.set_language(crate::i18n::initial(prefs.language.as_deref()).into());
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

    views::setup::install(window, &ctx);
    views::home::install(window, &ctx);
    views::launch::install(window, &ctx);
    views::settings::install(window, &ctx);
    views::storage::install(window, &ctx);
    views::profiles::install(window, &ctx);
    views::logs::install(window, &ctx);
    Ok(ctx)
}

/// The page names `--screenshot` takes.
pub fn page_named(name: &str) -> Option<Page> {
    Some(match name {
        "home" => Page::Home,
        "settings" => Page::Settings,
        "profiles" => Page::Profiles,
        "logs" => Page::Logs,
        "setup" => Page::Setup,
        "launch" => Page::Launch,
        _ => return None,
    })
}

/// `--screenshot <page> <file.png> [WIDTHxHEIGHT]`: renders one page off screen with Slint's software renderer
/// and writes a PNG. No window opens and the display is not touched. Uses the same data root as a normal start
/// (point `XMEM_LAUNCHER_HOME` at a throwaway folder for review shots); takes no instance lock.
pub fn screenshot(
    page: &str,
    out: &std::path::Path,
    size: (u32, u32),
    section: Option<&str>,
    demo: Option<&str>,
) -> Result<()> {
    use slint::Rgb8Pixel;
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Platform, WindowAdapter};

    type Queue = std::sync::Arc<std::sync::Mutex<Vec<Box<dyn FnOnce() + Send>>>>;
    struct Offscreen(Rc<MinimalSoftwareWindow>, Queue);
    struct Proxy(Queue);
    impl slint::platform::EventLoopProxy for Proxy {
        fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> {
            Ok(())
        }
        fn invoke_from_event_loop(
            &self,
            event: Box<dyn FnOnce() + Send>,
        ) -> Result<(), slint::EventLoopError> {
            self.0.lock().unwrap().push(event);
            Ok(())
        }
    }
    impl Platform for Offscreen {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
        fn new_event_loop_proxy(&self) -> Option<Box<dyn slint::platform::EventLoopProxy>> {
            Some(Box::new(Proxy(self.1.clone())))
        }
    }

    let page = page_named(page).with_context(|| format!("no page called {page}"))?;
    let (width, height) = size;
    let surface = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let queue: Queue = Default::default();
    slint::platform::set_platform(Box::new(Offscreen(surface.clone(), queue.clone())))
        .map_err(|e| anyhow::anyhow!("set the off-screen platform: {e}"))?;
    surface.set_size(slint::PhysicalSize::new(width, height));

    let paths = paths::current()?;
    let prefs = Prefs::load_or_default(&paths);
    let window = AppWindow::new().context("make the launcher window")?;
    let _ctx = build(&window, paths, prefs)?;
    window.global::<Shell>().set_page(page);
    if let Some(section) = section {
        anyhow::ensure!(
            page == Page::Settings,
            "--screenshot-section is only for Settings"
        );
        window
            .global::<launcher_ui::SettingsView>()
            .invoke_select_section(section.into());
    }
    if let Some(demo) = demo {
        anyhow::ensure!(page == Page::Launch, "--screenshot-demo is only for launch");
        anyhow::ensure!(
            demo == "build" || demo == "failed",
            "unknown progress demo {demo}"
        );
    }
    window.show().context("show the off-screen window")?;
    // Let the views' background loads (lists, sizes, git state) land before drawing: run what they post to the
    // event loop for a moment, the way the real loop would.
    let settle = std::time::Instant::now() + std::time::Duration::from_millis(1500);
    while std::time::Instant::now() < settle {
        let posted: Vec<_> = std::mem::take(&mut *queue.lock().unwrap());
        for f in posted {
            f();
        }
        slint::platform::update_timers_and_animations();
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    if let Some(demo) = demo {
        views::launch::screenshot_demo(&window, demo)?;
    }

    let mut pixels = vec![Rgb8Pixel::default(); (width * height) as usize];
    surface.request_redraw();
    surface.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, width as usize);
    });
    let rgb: Vec<u8> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
    crate::fsx::write_atomic(out, &png(width, height, &rgb)?)?;
    println!("{}", out.display());
    Ok(())
}

/// A minimal RGB8 PNG encoder (flate2 for the zlib stream).
fn png(width: u32, height: u32, rgb: &[u8]) -> Result<Vec<u8>> {
    use std::io::Write;
    fn crc(bytes: &[u8]) -> u32 {
        let mut c = 0xffff_ffffu32;
        for &b in bytes {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let sum = crc(&out[start..]);
        out.extend_from_slice(&sum.to_be_bytes());
    }
    let row = width as usize * 3;
    anyhow::ensure!(rgb.len() == row * height as usize, "pixel buffer size");
    let mut raw = Vec::with_capacity((row + 1) * height as usize);
    for line in rgb.chunks(row) {
        raw.push(0);
        raw.extend_from_slice(line);
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&raw)?;
    let idat = z.finish()?;
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &idat);
    chunk(&mut out, b"IEND", &[]);
    Ok(out)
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
    fn png_header_and_size_check() {
        let png = super::png(2, 1, &[255, 0, 0, 0, 255, 0]).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        assert!(super::png(2, 2, &[0; 6]).is_err());
    }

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
