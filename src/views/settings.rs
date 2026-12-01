//! Settings screens (ui/settings.slint). Curated and advanced profile settings are validated before saving.
use std::rc::Rc;

use anyhow::{Context, Result};
use launcher_ui::{AppWindow, Locale, ProtonRow, SettingRow, SettingsView};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::app::AppContext;
use crate::events::{Event, JobKind, Outcome};
use crate::prefs::{Channel, Upstream};
use crate::profiles::{Profile, ProtonChoice};
use crate::settings::{self, Catalog, Group, Kind, SettingsValues};
use crate::source::Source;

fn page_groups(section: &str) -> &'static [Group] {
    match section {
        "Game" => &[Group::Game],
        "Display and graphics" => &[Group::Display, Group::Graphics],
        "Performance" => &[Group::Performance],
        "Audio and controller" => &[Group::Audio, Group::Controller],
        _ => &[],
    }
}

fn model_rows(catalog: &Catalog, values: &SettingsValues, section: &str) -> Vec<SettingRow> {
    let advanced = section == "Advanced";
    catalog
        .setting
        .iter()
        .filter(|s| page_groups(section).contains(&s.group))
        .map(|s| {
            let raw_value = values
                .curated
                .get(&s.key)
                .cloned()
                .unwrap_or_else(|| s.default.clone());
            let value = if s.kind == Kind::Choice {
                s.choices
                    .iter()
                    .position(|v| v == &raw_value)
                    .and_then(|i| s.choice_labels.get(i))
                    .cloned()
                    .unwrap_or(raw_value)
            } else {
                raw_value
            };
            let note = if s.needs.is_some() && value != s.default {
                "The FSR 4 files are downloaded on the next build."
            } else {
                ""
            };
            SettingRow {
                key: s.key.clone().into(),
                label: s.label.clone().into(),
                help: s.help.clone().into(),
                value: value.into(),
                kind: match s.kind {
                    Kind::Bool => "bool",
                    Kind::Choice => "choice",
                    Kind::Int => "int",
                    Kind::Resolution => "resolution",
                    Kind::Text => "text",
                }
                .into(),
                options: ModelRc::new(VecModel::from(
                    s.choice_labels
                        .iter()
                        .map(|x| x.as_str().into())
                        .collect::<Vec<slint::SharedString>>(),
                )),
                note: note.into(),
                error: "".into(),
            }
        })
        .chain(if advanced {
            values
                .advanced
                .iter()
                .map(|(key, value)| SettingRow {
                    key: key.clone().into(),
                    label: key.clone().into(),
                    help: "Advanced environment setting".into(),
                    value: value.clone().into(),
                    kind: "advanced".into(),
                    options: ModelRc::new(VecModel::from(Vec::<slint::SharedString>::new())),
                    note: "".into(),
                    error: "".into(),
                })
                .collect::<Vec<_>>()
                .into_iter()
        } else {
            Vec::new().into_iter()
        })
        .collect()
}

fn rows(ctx: &AppContext, profile: &Profile, section: &str) -> Vec<SettingRow> {
    model_rows(&ctx.catalog, &profile.settings, section)
}

fn apply_edit(
    catalog: &Catalog,
    values: &mut SettingsValues,
    key: &str,
    value: &str,
) -> Result<()> {
    let setting = catalog.get(key).context("Unknown setting")?;
    let value = if setting.kind == Kind::Choice {
        setting
            .choice_labels
            .iter()
            .position(|label| label == value)
            .and_then(|i| setting.choices.get(i))
            .map(String::as_str)
            .unwrap_or(value)
    } else {
        value
    };
    settings::validate(catalog, key, value, false)
        .map_err(|e| anyhow::anyhow!(format!("{e:?}")))?;
    if value == setting.default {
        values.curated.remove(key);
    } else {
        values.curated.insert(
            key.into(),
            if setting.kind == Kind::Resolution {
                settings::normalise(value)
            } else {
                value.into()
            },
        );
    }
    Ok(())
}

fn set_rows(window: &AppWindow, ctx: &AppContext) {
    if let Ok(profile) = ctx.active_profile() {
        let view = window.global::<SettingsView>();
        view.set_profile_name(profile.name.clone().into());
        let section = view.get_section();
        view.set_rows(ModelRc::new(VecModel::from(rows(
            ctx,
            &profile,
            section.as_ref(),
        ))));
    }
}

fn save_curated(ctx: &AppContext, key: &str, value: &str) -> Result<()> {
    let mut profile = ctx.active_profile()?;
    apply_edit(&ctx.catalog, &mut profile.settings, key, value)?;
    ctx.profiles().save(&profile)
}

pub fn install(window: &AppWindow, ctx: &Rc<AppContext>) {
    let view = window.global::<SettingsView>();
    let section_ctx = ctx.clone();
    let weak = window.as_weak();
    view.on_select_section(move |section| {
        if let Some(window) = weak.upgrade() {
            let v = window.global::<SettingsView>();
            v.set_section(section);
            set_rows(&window, &section_ctx);
        }
    });
    let weak = window.as_weak();
    let edit_ctx = ctx.clone();
    view.on_edit_setting(move |key, value| {
        if let Some(window) = weak.upgrade() {
            match save_curated(&edit_ctx, &key, &value) {
                Ok(()) => {
                    window.global::<SettingsView>().set_message("".into());
                    set_rows(&window, &edit_ctx);
                }
                Err(error) => window
                    .global::<SettingsView>()
                    .set_message(error.to_string().into()),
            }
        }
    });
    let weak = window.as_weak();
    let reset_ctx = ctx.clone();
    view.on_reset_page(move || {
        if let Some(window) = weak.upgrade()
            && let Ok(mut profile) = reset_ctx.active_profile()
        {
            let section = window.global::<SettingsView>().get_section();
            for setting in reset_ctx
                .catalog
                .setting
                .iter()
                .filter(|s| page_groups(section.as_ref()).contains(&s.group))
            {
                profile.settings.curated.remove(&setting.key);
            }
            if reset_ctx.profiles().save(&profile).is_ok() {
                window
                    .global::<SettingsView>()
                    .set_message("Settings reset to upstream defaults.".into());
            }
            set_rows(&window, &reset_ctx);
        }
    });
    let weak = window.as_weak();
    let add_ctx = ctx.clone();
    view.on_advanced_add(move |key, value| {
        if let Some(window) = weak.upgrade() {
            let result = (|| -> Result<()> {
                settings::validate(&add_ctx.catalog, &key, &value, true)
                    .map_err(|e| anyhow::anyhow!(format!("{e:?}")))?;
                let mut profile = add_ctx.active_profile()?;
                profile
                    .settings
                    .advanced
                    .push((key.to_string(), value.to_string()));
                add_ctx.profiles().save(&profile)
            })();
            let saved = result.is_ok();
            window.global::<SettingsView>().set_message(
                result
                    .err()
                    .map_or_else(String::new, |e| e.to_string())
                    .into(),
            );
            if saved {
                set_rows(&window, &add_ctx);
            }
        }
    });
    let weak = window.as_weak();
    let edit_ctx = ctx.clone();
    view.on_advanced_edit(move |index, key, value| {
        if let Some(window) = weak.upgrade() {
            let result = (|| -> Result<()> {
                settings::validate(&edit_ctx.catalog, &key, &value, true)
                    .map_err(|e| anyhow::anyhow!(format!("{e:?}")))?;
                let mut profile = edit_ctx.active_profile()?;
                let row = profile
                    .settings
                    .advanced
                    .get_mut(index as usize)
                    .context("Advanced setting no longer exists")?;
                *row = (key.to_string(), value.to_string());
                edit_ctx.profiles().save(&profile)
            })();
            let saved = result.is_ok();
            window.global::<SettingsView>().set_message(
                result
                    .err()
                    .map_or_else(String::new, |e| e.to_string())
                    .into(),
            );
            if saved {
                set_rows(&window, &edit_ctx);
            }
        }
    });
    let weak = window.as_weak();
    let remove_ctx = ctx.clone();
    view.on_advanced_remove(move |index| {
        if let Some(window) = weak.upgrade() {
            if let Ok(mut profile) = remove_ctx.active_profile()
                && (index as usize) < profile.settings.advanced.len()
            {
                profile.settings.advanced.remove(index as usize);
                let _ = remove_ctx.profiles().save(&profile);
            }
            set_rows(&window, &remove_ctx);
        }
    });
    let proton_ctx = ctx.clone();
    view.on_proton_select(move |choice| {
        if choice == "latest"
            && let Ok(mut p) = proton_ctx.active_profile()
        {
            p.proton = ProtonChoice::LatestGe;
            let _ = proton_ctx.profiles().save(&p);
        } else if let Ok(mut p) = proton_ctx.active_profile() {
            let path = std::path::PathBuf::from(choice.as_str());
            if crate::proton::is_proton(&path) {
                p.proton = ProtonChoice::Path { path };
                let _ = proton_ctx.profiles().save(&p);
            }
        }
    });
    let weak_browse = window.as_weak();
    let browse_ctx = ctx.clone();
    view.on_proton_browse(move || {
        let path = rfd::FileDialog::new()
            .set_title("Choose a Proton folder")
            .pick_folder();
        if let Some(path) = path {
            if crate::proton::is_proton(&path) {
                if let Ok(mut p) = browse_ctx.active_profile() {
                    p.proton = ProtonChoice::Path { path };
                    let _ = browse_ctx.profiles().save(&p);
                }
            } else if let Some(window) = weak_browse.upgrade() {
                window
                    .global::<SettingsView>()
                    .set_message("This folder is not a Proton (it has no files/bin/wine).".into());
            }
        }
    });
    let check_ctx = ctx.clone();
    let weak = window.as_weak();
    view.on_proton_check(move || {
        if let Some(window) = weak.upgrade() {
            window
                .global::<SettingsView>()
                .set_update_status("Checking for GE-Proton…".into());
        }
        let paths = check_ctx.paths.clone();
        let sink = check_ctx.sink.clone();
        let _ = check_ctx
            .jobs
            .spawn(JobKind::ProtonInstall, sink, move |job, sink, cancel| {
                let release = crate::proton::latest_release(&paths)?;
                let latest = crate::proton::newest_managed(&paths);
                let text = if latest
                    .as_ref()
                    .is_some_and(|p| p.ge.is_some_and(|v| v >= release.version))
                {
                    format!("{} is the newest.", release.version.name())
                } else {
                    format!("{} is available.", release.version.name())
                };
                sink.send(Event::Line { job, text });
                if cancel.is_cancelled() {
                    return Ok(Outcome::Cancelled);
                }
                Ok(Outcome::Done)
            });
    });
    let install_ctx = ctx.clone();
    view.on_proton_install(move || {
        let paths = install_ctx.paths.clone();
        let sink = install_ctx.sink.clone();
        let _ = install_ctx
            .jobs
            .spawn(JobKind::ProtonInstall, sink, move |job, sink, cancel| {
                let release = crate::proton::latest_release(&paths)?;
                crate::proton::install(&paths, &release, job, sink, cancel)?;
                sink.send(Event::ProtonsChanged);
                Ok(Outcome::Done)
            });
    });
    let source_ctx = ctx.clone();
    view.on_source_save(move |url, branch| {
        if source_ctx.jobs.busy() {
            if let Some(w) = source_ctx.window.upgrade() {
                w.global::<SettingsView>()
                    .set_message("Source cannot change while a build or play is running.".into());
            }
            return;
        }
        let mut prefs = source_ctx.prefs.borrow_mut();
        prefs.upstream = Upstream {
            url: url.to_string(),
            branch: branch.to_string(),
        };
        drop(prefs);
        let _ = source_ctx.save_prefs();
    });
    let pin_ctx = ctx.clone();
    view.on_pin_change(move |enabled, sha| {
        pin_ctx.prefs.borrow_mut().pin = if enabled && !sha.is_empty() {
            Some(sha.to_string())
        } else {
            None
        };
        let _ = pin_ctx.save_prefs();
    });
    let channel_ctx = ctx.clone();
    view.on_channel_change(move |nightly| {
        channel_ctx.prefs.borrow_mut().channel = if nightly {
            Channel::Nightly
        } else {
            Channel::Stable
        };
        let _ = channel_ctx.save_prefs();
    });
    let lang_ctx = ctx.clone();
    let lang_weak = window.as_weak();
    view.on_language_change(move |language| {
        lang_ctx.prefs.borrow_mut().language = if language.is_empty() {
            None
        } else {
            Some(language.to_string())
        };
        let _ = lang_ctx.save_prefs();
        if let Some(window) = lang_weak.upgrade() {
            window.global::<Locale>().set_language(language);
        }
    });
    crate::ui_events::subscribe({
        let weak = window.as_weak();
        move |event| {
            if let Some(window) = weak.upgrade() {
                if let Event::Line { text, .. } = event {
                    let view = window.global::<SettingsView>();
                    view.set_update_status(text.clone().into());
                    view.set_download_available(text.ends_with(" is available."));
                }
                if let Event::Progress { done, total, .. } = event {
                    let percent = if *total == 0 {
                        0
                    } else {
                        (done.saturating_mul(100) / total).min(100) as i32
                    };
                    window
                        .global::<SettingsView>()
                        .set_download_progress(percent);
                }
                if let Event::Finished {
                    outcome: Outcome::Failed { message, .. },
                    ..
                } = event
                {
                    window
                        .global::<SettingsView>()
                        .set_update_status(message.into());
                }
            }
        }
    });
    let prefs = ctx.prefs.borrow();
    view.set_repository(prefs.upstream.url.clone().into());
    view.set_branch(prefs.upstream.branch.clone().into());
    view.set_pin_enabled(prefs.pin.is_some());
    view.set_pin(prefs.pin.clone().unwrap_or_default().into());
    view.set_nightly(prefs.channel == Channel::Nightly);
    view.set_language(prefs.language.clone().unwrap_or_default().into());
    drop(prefs);
    let proton_label = match ctx.active_profile().map(|p| p.proton) {
        Ok(ProtonChoice::LatestGe) => "Latest GE-Proton is selected.".to_string(),
        Ok(ProtonChoice::Path { path }) => format!("{} is selected.", path.display()),
        Err(_) => "Choose a Proton for this profile.".into(),
    };
    view.set_proton_status(proton_label.into());
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    let detected: Vec<ProtonRow> = crate::proton::detect(&ctx.paths, &home)
        .into_iter()
        .map(|p| ProtonRow {
            path: p.path.to_string_lossy().into_owned().into(),
            label: format!(
                "{} · {}",
                p.name,
                match p.origin {
                    crate::proton::ProtonOrigin::Managed => "Launcher",
                    crate::proton::ProtonOrigin::CompatTool => "Steam compatibility tool",
                    crate::proton::ProtonOrigin::SteamApp => "Steam",
                }
            )
            .into(),
            warning: if p.warns() {
                "Not GE-Proton 11-15 or newer: it may lack the wineserver fixes VIctory needs."
                    .into()
            } else {
                "".into()
            },
        })
        .collect();
    view.set_protons(ModelRc::new(VecModel::from(detected)));
    // The history is intentionally read on the UI thread as required by the screen contract.
    let prefs = ctx.prefs.borrow();
    let source = Source {
        paths: &ctx.paths,
        upstream: &prefs.upstream,
    };
    let history: Vec<slint::SharedString> = source
        .history(30)
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.sha.into())
        .collect();
    view.set_history(ModelRc::new(VecModel::from(history)));
    drop(prefs);
    set_rows(window, ctx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curated_rows_follow_groups_and_default_edits_are_omitted() {
        let catalog = Catalog::builtin().unwrap();
        let mut values = SettingsValues::default();
        let game = model_rows(&catalog, &values, "Game");
        assert!(
            game.iter()
                .any(|row| row.key == "CONSOLE" && row.value == "Series X")
        );
        assert!(!game.iter().any(|row| row.key == "MUTE"));
        apply_edit(&catalog, &mut values, "CONSOLE", "Series S").unwrap();
        assert_eq!(values.curated["CONSOLE"], "series-s");
        apply_edit(&catalog, &mut values, "CONSOLE", "Series X").unwrap();
        assert!(!values.curated.contains_key("CONSOLE"));
        assert!(apply_edit(&catalog, &mut values, "CONSOLE", "Unknown").is_err());
    }

    #[test]
    fn advanced_validation_preserves_row_order_and_rejects_reserved_keys() {
        let catalog = Catalog::builtin().unwrap();
        let mut values = SettingsValues {
            curated: Default::default(),
            advanced: vec![("A".into(), "1".into()), ("B".into(), "2".into())],
        };
        assert!(settings::validate(&catalog, "WINEPREFIX", "/tmp", true).is_err());
        settings::validate(&catalog, "CUSTOM", "ok", true).unwrap();
        values.advanced[0] = ("A".into(), "edited".into());
        let rows = model_rows(&catalog, &values, "Advanced");
        assert_eq!(
            rows.iter()
                .map(|row| row.key.to_string())
                .collect::<Vec<_>>(),
            ["A", "B"]
        );
        assert_eq!(rows[0].value, "edited");
    }

    #[test]
    fn model_rows_are_built_from_catalog_and_include_only_the_selected_groups() {
        let catalog = Catalog::builtin().unwrap();
        let rows = model_rows(&catalog, &SettingsValues::default(), "Display and graphics");
        assert!(rows.iter().any(|row| row.key == "VICTORY_OUTPUT"));
        assert!(rows.iter().any(|row| row.key == "VICTORY_FULLSCREEN"));
        assert!(!rows.iter().any(|row| row.key == "CONSOLE"));
    }

    #[test]
    fn advanced_validation_errors_remain_player_readable() {
        let catalog = Catalog::builtin().unwrap();
        let bad_name = settings::validate(&catalog, "bad-name", "1", true).unwrap_err();
        let reserved = settings::validate(&catalog, "WINEPREFIX", "/tmp/prefix", true).unwrap_err();
        assert_eq!(format!("{bad_name:?}"), "NotAName");
        assert_eq!(format!("{reserved:?}"), "Reserved");
    }
}
