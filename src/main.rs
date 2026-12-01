//! xmem Launcher: builds VIctory-xmem from upstream, keeps each profile's Proton prefix and saves, and plays.
//!

mod app;
mod backups;
mod builder;
mod controller;
mod desktop;
mod events;
mod flows;
mod fsx;
mod i18n;
mod jobs;
mod logbook;
mod paths;
mod play;
mod prefs;
mod profiles;
mod proton;
mod renderer;
mod settings;
mod source;
mod steam;
mod storage;
#[cfg(test)]
mod testkit;
mod ui_events;
mod update;
mod views;

use std::process::ExitCode;

/// What the command line asks for. Parsed by hand: the launcher takes few flags (Longshot does the same).
#[derive(Debug, PartialEq, Eq)]
enum Command {
    /// Open the window.
    Window,
    /// Start up without a window and report whether everything the launcher needs loads (the updater runs this on
    /// a staged release before swapping it in).
    SelfCheck,
    /// Play without the launcher window (Steam tiles and desktop shortcuts).
    Play {
        profile: Option<String>,
    },
    /// Swap back the launcher kept as `<name>.old` by the last self-update.
    Rollback,
    Version,
    Help,
    /// Render one page off screen to a PNG (review shots; nothing appears on the display).
    Screenshot {
        page: String,
        out: String,
        size: (u32, u32),
        section: Option<String>,
        demo: Option<String>,
        step: Option<i32>,
    },
}

fn parse(args: &[String]) -> Result<Command, String> {
    let mut command = Command::Window;
    let mut profile = None;
    let mut screenshot_section = None;
    let mut screenshot_demo = None;
    let mut screenshot_step = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--self-check" => command = Command::SelfCheck,
            "--play" => command = Command::Play { profile: None },
            "--profile" => profile = Some(it.next().ok_or("--profile needs a profile id")?.clone()),
            "--rollback" => command = Command::Rollback,
            "--screenshot-section" => {
                screenshot_section = Some(
                    it.next()
                        .ok_or("--screenshot-section needs a section")?
                        .clone(),
                )
            }
            "--screenshot-demo" => {
                screenshot_demo = Some(
                    it.next()
                        .ok_or("--screenshot-demo needs build, failed or controller")?
                        .clone(),
                )
            }
            "--screenshot-step" => {
                let value = it
                    .next()
                    .ok_or("--screenshot-step needs a number from 1 to 5")?;
                let step: i32 = value
                    .parse()
                    .map_err(|_| "screenshot step must be 1 to 5")?;
                if !(1..=5).contains(&step) {
                    return Err("screenshot step must be 1 to 5".into());
                }
                screenshot_step = Some(step - 1);
            }
            "--version" => command = Command::Version,
            "--screenshot" => {
                let page = it.next().ok_or("--screenshot needs a page")?.clone();
                let out = it
                    .next()
                    .ok_or("--screenshot needs an output file")?
                    .clone();
                let mut size = (1280, 800);
                if let Some(spec) = it.clone().next().filter(|s| !s.starts_with("--")) {
                    let (w, h) = spec.split_once('x').ok_or("size is WIDTHxHEIGHT")?;
                    size = (
                        w.parse().map_err(|_| "bad width")?,
                        h.parse().map_err(|_| "bad height")?,
                    );
                    it.next();
                }
                command = Command::Screenshot {
                    page,
                    out,
                    size,
                    section: screenshot_section.clone(),
                    demo: screenshot_demo.clone(),
                    step: screenshot_step,
                };
            }
            "--help" | "-h" => command = Command::Help,
            // Read by app.rs before the window is made (Slint's software renderer).
            "--software-renderer" => {}
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if let Command::Screenshot {
        section,
        demo,
        step,
        ..
    } = &mut command
    {
        *section = screenshot_section;
        *demo = screenshot_demo;
        *step = screenshot_step;
    }
    if let Command::Play { profile: p } = &mut command {
        *p = profile;
    } else if profile.is_some() {
        return Err("--profile goes with --play".into());
    }
    Ok(command)
}

const USAGE: &str = "usage: xmem-launcher [--play [--profile <id>]] [--self-check] [--rollback] [--screenshot <page> <file.png> [WIDTHxHEIGHT] [--screenshot-step 1..5] [--screenshot-section <name>] [--screenshot-demo build|failed|update|controller|shortcuts|shortcuts-built]] [--software-renderer] [--version]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match parse(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let result = match command {
        Command::Window => app::run(args.iter().any(|a| a == "--software-renderer")),
        Command::SelfCheck => app::self_check(),
        Command::Play { profile } => play::play_headless(profile.as_deref()),
        Command::Rollback => update::rollback(),
        Command::Screenshot {
            page,
            out,
            size,
            section,
            demo,
            step,
        } => app::screenshot(
            &page,
            std::path::Path::new(&out),
            size,
            section.as_deref(),
            demo.as_deref(),
            step,
        ),
        Command::Version => {
            println!("xmem-launcher {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Command::Help => {
            println!("{USAGE}");
            Ok(())
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn command_line() {
        assert_eq!(parse(&args(&[])), Ok(Command::Window));
        assert_eq!(parse(&args(&["--software-renderer"])), Ok(Command::Window));
        assert_eq!(
            parse(&args(&["--play"])),
            Ok(Command::Play { profile: None })
        );
        assert_eq!(
            parse(&args(&["--play", "--profile", "p-1a2b3c4d"])),
            Ok(Command::Play {
                profile: Some("p-1a2b3c4d".into())
            })
        );
        assert!(parse(&args(&["--profile", "default"])).is_err());
        assert!(parse(&args(&["--profile"])).is_err());
        assert!(parse(&args(&["--nope"])).is_err());
        assert_eq!(
            parse(&args(&["--screenshot", "home", "/t/a.png", "800x600"])),
            Ok(Command::Screenshot {
                page: "home".into(),
                out: "/t/a.png".into(),
                size: (800, 600),
                section: None,
                demo: None,
                step: None,
            })
        );
        assert_eq!(
            parse(&args(&[
                "--screenshot",
                "settings",
                "/t/s.png",
                "--screenshot-section",
                "Storage"
            ])),
            Ok(Command::Screenshot {
                page: "settings".into(),
                out: "/t/s.png".into(),
                size: (1280, 800),
                section: Some("Storage".into()),
                demo: None,
                step: None
            })
        );
        assert_eq!(
            parse(&args(&[
                "--screenshot",
                "launch",
                "/t/l.png",
                "--screenshot-demo",
                "failed"
            ])),
            Ok(Command::Screenshot {
                page: "launch".into(),
                out: "/t/l.png".into(),
                size: (1280, 800),
                section: None,
                demo: Some("failed".into()),
                step: None
            })
        );
        assert!(parse(&args(&["--screenshot", "home"])).is_err());
        assert_eq!(
            parse(&args(&[
                "--screenshot",
                "setup",
                "/t/setup.png",
                "1024x700",
                "--screenshot-step",
                "3"
            ])),
            Ok(Command::Screenshot {
                page: "setup".into(),
                out: "/t/setup.png".into(),
                size: (1024, 700),
                section: None,
                demo: None,
                step: Some(2),
            })
        );
        assert!(
            parse(&args(&[
                "--screenshot",
                "setup",
                "/t/s.png",
                "--screenshot-step",
                "0"
            ]))
            .is_err()
        );
    }
}
