//! Settings screens (ui/settings.slint). Curated and advanced profile settings are validated before saving.
use std::rc::Rc;

use anyhow::{Context, Result};
use launcher_ui::{AppWindow, Locale, ProtonRow, SettingRow, SettingsView, SteamRow};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::app::AppContext;
use crate::events::{Event, JobKind, Outcome};
use crate::prefs::{Channel, Upstream};
use crate::profiles::{Profile, ProtonChoice};
use crate::settings::{self, Catalog, Group, Kind, SettingsValues};
use crate::source::Source;

/// The last option of a setting that also takes a typed value (`custom` in the catalog); the UI matches this text.
const CUSTOM: &str = "Custom…";

fn page_groups(section: &str) -> &'static [Group] {
    match section {
        "Game" => &[Group::Game],
        "Display and graphics" => &[Group::Display, Group::Graphics],
        "Performance" => &[Group::Performance],
        "Audio and controller" => &[Group::Audio, Group::Controller],
        _ => &[],
    }
}

/// `fsr4_ready`: the FSR 4 files are already built in, or every build includes them.
fn model_rows(
    catalog: &Catalog,
    values: &SettingsValues,
    section: &str,
    fsr4_ready: bool,
) -> Vec<SettingRow> {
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
            let changed = raw_value != s.default;
            let listed = s
                .choices
                .iter()
                .position(|v| v == &raw_value)
                .and_then(|i| s.choice_labels.get(i))
                .cloned();
            let custom = s.custom && listed.is_none();
            let text = raw_value.clone();
            let value = if custom {
                CUSTOM.to_owned()
            } else {
                listed.unwrap_or(raw_value)
            };
            let note = if s.needs.is_some() && changed && !fsr4_ready {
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
                    Kind::Resolution if s.custom => "choice-custom",
                    Kind::Resolution if !s.choices.is_empty() => "choice",
                    Kind::Resolution => "resolution",
                    Kind::Text => "text",
                }
                .into(),
                options: ModelRc::new(VecModel::from(
                    s.choice_labels
                        .iter()
                        .map(String::as_str)
                        .chain(s.custom.then_some(CUSTOM))
                        .map(Into::into)
                        .collect::<Vec<slint::SharedString>>(),
                )),
                note: note.into(),
                error: "".into(),
                custom,
                text: text.into(),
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
                    custom: false,
                    text: "".into(),
                })
                .collect::<Vec<_>>()
                .into_iter()
        } else {
            Vec::new().into_iter()
        })
        .collect()
}

fn rows(ctx: &AppContext, profile: &Profile, section: &str) -> Vec<SettingRow> {
    let fsr4_ready =
        ctx.prefs.borrow().include_fsr4 || crate::flows::fsr4_files_present(&ctx.paths);
    model_rows(&ctx.catalog, &profile.settings, section, fsr4_ready)
}

fn apply_edit(
    catalog: &Catalog,
    values: &mut SettingsValues,
    key: &str,
    value: &str,
) -> Result<()> {
    let setting = catalog.get(key).context("Unknown setting")?;
    let value = if !setting.choices.is_empty() {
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

fn proton_row(install: &crate::proton::ProtonInstall) -> ProtonRow {
    let detail = match install.origin {
        crate::proton::ProtonOrigin::Managed => crate::i18n::t("Downloaded by the launcher"),
        crate::proton::ProtonOrigin::CompatTool => install.ge.map_or_else(
            || crate::i18n::t("Steam compatibility tool"),
            |version| {
                crate::i18n::tf(
                    "{version} · Steam compatibility tool",
                    &[("version", &version.name())],
                )
            },
        ),
        crate::proton::ProtonOrigin::SteamApp => install.ge.map_or_else(
            || crate::i18n::t("Steam Proton"),
            |version| crate::i18n::tf("{version} · Steam", &[("version", &version.name())]),
        ),
    };
    let label = if install.name.trim().is_empty() {
        install
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| crate::i18n::t("Unknown Proton"))
    } else {
        install.name.clone()
    };
    ProtonRow {
        path: install.path.to_string_lossy().into_owned().into(),
        label: label.into(),
        detail: detail.into(),
    }
}

fn proton_rows(installs: &[crate::proton::ProtonInstall]) -> Vec<ProtonRow> {
    installs.iter().map(proton_row).collect()
}

/// Shows `rows`, changing only the rows that differ when the page has the same rows, so the field being typed in
/// (or the one just clicked) is not recreated and keeps its focus.
fn update_rows(view: &SettingsView, rows: Vec<SettingRow>) {
    use slint::Model;
    let current = view.get_rows();
    if current.row_count() == rows.len()
        && rows
            .iter()
            .enumerate()
            .all(|(i, row)| current.row_data(i).is_some_and(|old| old.key == row.key))
    {
        for (i, row) in rows.into_iter().enumerate() {
            if current.row_data(i).as_ref() != Some(&row) {
                current.set_row_data(i, row);
            }
        }
    } else {
        view.set_rows(ModelRc::new(VecModel::from(rows)));
    }
}

fn set_rows(window: &AppWindow, ctx: &AppContext) {
    if let Ok(profile) = ctx.active_profile() {
        let view = window.global::<SettingsView>();
        view.set_profile_name(profile.name.clone().into());
        view.set_profile_kicker(profile.name.to_uppercase().into());
        let section = view.get_section();
        update_rows(&view, rows(ctx, &profile, section.as_ref()));
    }
}

fn save_curated(ctx: &AppContext, key: &str, value: &str) -> Result<()> {
    let mut profile = ctx.active_profile()?;
    apply_edit(&ctx.catalog, &mut profile.settings, key, value)?;
    ctx.profiles().save(&profile)
}

fn refresh_steam(window: &AppWindow, ctx: &AppContext) {
    let rows = ctx
        .profiles()
        .list()
        .unwrap_or_default()
        .into_iter()
        .map(|profile| SteamRow {
            id: profile.id.as_str().into(),
            name: profile.name.into(),
            added: crate::steam::is_added(&profile.id).unwrap_or(false),
        })
        .collect::<Vec<_>>();
    window
        .global::<SettingsView>()
        .set_steam_rows(ModelRc::new(VecModel::from(rows)));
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
                    .set_message(crate::i18n::t(&error.to_string()).into()),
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
                    .set_message(crate::i18n::t("Settings reset to upstream defaults.").into());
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
            let view = window.global::<SettingsView>();
            let error = result
                .err()
                .map_or_else(String::new, |e| crate::i18n::t(&e.to_string()));
            view.set_message(error.clone().into());
            view.set_advanced_error(error.into());
            view.set_advanced_error_index(-1);
            if saved {
                view.set_advanced_error("".into());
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
            let view = window.global::<SettingsView>();
            let error = result
                .err()
                .map_or_else(String::new, |e| crate::i18n::t(&e.to_string()));
            view.set_message(error.clone().into());
            view.set_advanced_error(error.into());
            view.set_advanced_error_index(if saved { -1 } else { index });
            if saved {
                view.set_advanced_error("".into());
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
            let view = window.global::<SettingsView>();
            view.set_advanced_error("".into());
            view.set_advanced_error_index(-1);
            set_rows(&window, &remove_ctx);
        }
    });
    let proton_ctx = ctx.clone();
    let proton_weak = window.as_weak();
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
        if let Some(w) = proton_weak.upgrade() {
            w.global::<SettingsView>().set_proton_choice(choice.clone());
        }
    });
    let weak_browse = window.as_weak();
    let browse_ctx = ctx.clone();
    view.on_proton_browse(move || {
        let path = rfd::FileDialog::new()
            .set_title(crate::i18n::t("Choose a Proton folder"))
            .pick_folder();
        if let Some(path) = path {
            if crate::proton::is_proton(&path) {
                if let Ok(mut p) = browse_ctx.active_profile() {
                    p.proton = ProtonChoice::Path { path };
                    let _ = browse_ctx.profiles().save(&p);
                }
            } else if let Some(window) = weak_browse.upgrade() {
                window.global::<SettingsView>().set_message(
                    crate::i18n::t("This folder is not a Proton (it has no files/bin/wine).")
                        .into(),
                );
            }
        }
    });
    let check_ctx = ctx.clone();
    let weak = window.as_weak();
    view.on_proton_check(move || {
        if let Some(window) = weak.upgrade() {
            window
                .global::<SettingsView>()
                .set_update_status(crate::i18n::t("Checking for GE-Proton…").into());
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
                    crate::i18n::tf(
                        "{version} is the newest.",
                        &[("version", &release.version.name())],
                    )
                } else {
                    crate::i18n::tf(
                        "{version} is available.",
                        &[("version", &release.version.name())],
                    )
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
                w.global::<SettingsView>().set_message(
                    crate::i18n::t("Source cannot change while a build or play is running.").into(),
                );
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
        if let Some(w) = source_ctx.window.upgrade() {
            let view = w.global::<SettingsView>();
            view.set_saved_repository(url);
            view.set_saved_branch(branch);
            view.set_source_edited(false);
        }
    });
    let pin_ctx = ctx.clone();
    let fsr_ctx = ctx.clone();
    let fsr_weak = window.as_weak();
    view.on_include_fsr4_changed(move |include| {
        fsr_ctx.prefs.borrow_mut().include_fsr4 = include;
        let _ = fsr_ctx.save_prefs();
        // The FSR 4 row's "downloaded on the next build" note depends on this.
        if let Some(window) = fsr_weak.upgrade() {
            set_rows(&window, &fsr_ctx);
        }
    });
    view.on_pin_change(move |enabled, sha| {
        pin_ctx.prefs.borrow_mut().pin = if enabled && !sha.is_empty() {
            Some(
                sha.split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_string(),
            )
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
        let active_language = if language.is_empty() {
            crate::i18n::detect()
        } else {
            language.to_string()
        };
        crate::i18n::set_language(&active_language);
        let _ = lang_ctx.save_prefs();
        if let Some(window) = lang_weak.upgrade() {
            window
                .global::<Locale>()
                .set_language(active_language.into());
        }
    });
    let update_ctx = ctx.clone();
    let update_weak = window.as_weak();
    view.on_check_updates(move || {
        if let Some(w) = update_weak.upgrade() {
            w.global::<SettingsView>()
                .set_update_status(crate::i18n::t("Checking for launcher updates…").into());
        }
        let channel = update_ctx.prefs.borrow().channel;
        let language = update_ctx
            .prefs
            .borrow()
            .language
            .clone()
            .unwrap_or_else(crate::i18n::detect);
        let sink = update_ctx.sink.clone();
        let weak = update_weak.clone();
        let cache = update_ctx.paths.cache.clone();
        std::thread::spawn(move || match crate::update::check(channel, &cache) {
            Ok(Some(release)) => {
                let tag = release.tag.clone();
                *super::home::update_release().lock().unwrap() = Some(release);
                sink.send(Event::LauncherUpdateAvailable { tag });
                let text = crate::i18n::lookup(&language, "A launcher update is available.");
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = weak.upgrade() {
                        w.global::<SettingsView>().set_update_status(text.into());
                    }
                });
            }
            Ok(None) => {
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = weak.upgrade() {
                        w.global::<SettingsView>().set_launcher_tag("".into());
                        w.global::<SettingsView>().set_update_status(
                            crate::i18n::t("You have the newest version.").into(),
                        );
                    }
                });
            }
            Err(error) => {
                let message = error.to_string();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = weak.upgrade() {
                        w.global::<SettingsView>()
                            .set_update_status(crate::i18n::t(&message).into());
                    }
                });
            }
        });
    });
    let update_weak = window.as_weak();
    view.on_show_changelog(move || {
        if let Some(release) = super::home::update_release().lock().unwrap().as_ref()
            && let Some(w) = update_weak.upgrade()
        {
            w.global::<SettingsView>()
                .set_launcher_changelog(crate::update::changelog(release).into());
        }
    });
    let update_weak = window.as_weak();
    view.on_close_changelog(move || {
        if let Some(w) = update_weak.upgrade() {
            w.global::<SettingsView>().set_launcher_changelog("".into());
        }
    });
    let install_ctx = ctx.clone();
    let update_weak = window.as_weak();
    let update_job = Rc::new(std::cell::Cell::new(None::<crate::jobs::JobId>));
    let update_job_handler = update_job.clone();
    view.on_update_launcher(move || {
        let Some(release) = super::home::update_release().lock().unwrap().clone() else {
            return;
        };
        if let Some(w) = update_weak.upgrade() {
            w.global::<SettingsView>().set_launcher_update_busy(true);
            w.global::<SettingsView>().set_update_status("".into());
        }
        let id = install_ctx.jobs.spawn(
            JobKind::LauncherUpdate,
            install_ctx.sink.clone(),
            move |job, sink, cancel| crate::update::install_job(&release, job, sink, cancel),
        );
        update_job_handler.set(id);
        if id.is_none()
            && let Some(w) = update_weak.upgrade()
        {
            w.global::<SettingsView>().set_launcher_update_busy(false);
            w.global::<SettingsView>()
                .set_update_status(crate::i18n::t("A job is already running.").into());
        }
    });
    let rollback_ctx = ctx.clone();
    let rollback_weak = window.as_weak();
    view.on_rollback_launcher(move || {
        if let Err(e) = crate::update::rollback() {
            if let Some(w) = rollback_weak.upgrade() {
                w.global::<SettingsView>()
                    .set_update_status(crate::i18n::t(&e.to_string()).into());
            }
        } else {
            let _ = rollback_ctx;
            let _ = crate::update::restart();
        }
    });
    let pref_ctx = ctx.clone();
    view.on_check_on_start_change(move |enabled| {
        pref_ctx.prefs.borrow_mut().check_on_start = enabled;
        let _ = pref_ctx.save_prefs();
    });
    let pref_ctx = ctx.clone();
    view.on_close_on_play_change(move |enabled| {
        pref_ctx.prefs.borrow_mut().close_on_play = enabled;
        let _ = pref_ctx.save_prefs();
    });
    let steam_ctx = ctx.clone();
    let steam_weak = window.as_weak();
    view.on_toggle_steam(move |id| {
        let Some(id) = crate::profiles::ProfileId::parse(&id) else {
            return;
        };
        let result = if crate::steam::is_added(&id).unwrap_or(false) {
            crate::steam::remove(&id)
        } else {
            crate::steam::add(&id)
        };
        if let Some(w) = steam_weak.upgrade() {
            w.global::<SettingsView>().set_message(
                result
                    .map_or_else(
                        |e| crate::i18n::t(&e.to_string()),
                        |_| crate::i18n::t("Restart Steam to see the tile."),
                    )
                    .into(),
            );
            refresh_steam(&w, &steam_ctx);
        }
    });
    let desktop_ctx = ctx.clone();
    let desktop_weak = window.as_weak();
    view.on_toggle_desktop(move || {
        let Some(window) = desktop_weak.upgrade() else {
            return;
        };
        let was_installed = window.global::<SettingsView>().get_desktop_installed();
        let result = if was_installed {
            crate::desktop::uninstall_entry(&desktop_ctx.paths)
        } else {
            std::env::var_os("APPIMAGE")
                .map(std::path::PathBuf::from)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "Applications menu integration requires running from an AppImage."
                    )
                })
                .and_then(|path| crate::desktop::install(&desktop_ctx.paths, &path))
        };
        {
            window.global::<SettingsView>().set_message(
                result
                    .as_ref()
                    .map_or_else(
                        |e| crate::i18n::t(&e.to_string()),
                        |_| crate::i18n::t("Applications menu entry updated."),
                    )
                    .into(),
            );
            if result.is_ok() {
                window
                    .global::<SettingsView>()
                    .set_desktop_installed(!was_installed);
            }
        }
    });
    crate::ui_events::subscribe({
        let weak = window.as_weak();
        let update_job = update_job.clone();
        move |event| {
            if let Some(window) = weak.upgrade() {
                if let Event::LauncherUpdateAvailable { tag } = event {
                    let view = window.global::<SettingsView>();
                    view.set_launcher_tag(tag.clone().into());
                    view.set_update_status(
                        crate::i18n::t("A launcher update is available.").into(),
                    );
                }
                if let Event::Progress { job, done, total } = event
                    && update_job.get() == Some(*job)
                {
                    view_progress(&window, *done, *total);
                }
                if let Event::Finished { job, outcome } = event
                    && update_job.get() == Some(*job)
                {
                    update_job.set(None);
                    let view = window.global::<SettingsView>();
                    view.set_launcher_update_busy(false);
                    view.set_launcher_update_progress(0);
                    match outcome {
                        Outcome::Done => {
                            if let Err(error) = crate::update::restart() {
                                view.set_update_status(crate::i18n::t(&error.to_string()).into());
                            }
                        }
                        Outcome::Failed { message, .. } => {
                            view.set_update_status(crate::i18n::t(message).into())
                        }
                        Outcome::Cancelled => {
                            view.set_update_status(crate::i18n::t("Update cancelled.").into())
                        }
                    }
                }
                if let Event::Line { text, .. } = event {
                    let view = window.global::<SettingsView>();
                    view.set_update_status(crate::i18n::t(text).into());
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
                        .set_update_status(crate::i18n::t(message).into());
                }
            }
        }
    });
    let prefs = ctx.prefs.borrow();
    view.set_repository(prefs.upstream.url.clone().into());
    view.set_branch(prefs.upstream.branch.clone().into());
    view.set_pin_enabled(prefs.pin.is_some());
    let pinned_sha = prefs.pin.clone().unwrap_or_default();
    view.set_nightly(prefs.channel == Channel::Nightly);
    view.set_check_on_start(prefs.check_on_start);
    view.set_close_on_play(prefs.close_on_play);
    view.set_language(prefs.language.clone().unwrap_or_default().into());
    drop(prefs);
    view.set_saved_repository(view.get_repository());
    view.set_saved_branch(view.get_branch());
    view.set_source_edited(false);
    view.set_launcher_version(env!("CARGO_PKG_VERSION").into());
    let appimage = std::env::var_os("APPIMAGE")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute());
    view.set_desktop_available(appimage.is_some());
    view.set_desktop_installed(
        crate::paths::xdg_data_home(&|name| std::env::var_os(name))
            .is_some_and(|data| data.join("applications/xmem-launcher.desktop").is_file()),
    );
    view.set_rollback_available(appimage.as_ref().is_some_and(|p| {
        let mut old = p.as_os_str().to_os_string();
        old.push(".old");
        std::path::PathBuf::from(old).is_file()
    }));
    refresh_steam(window, ctx);
    let proton_label =
        crate::proton::latest_ge_detail(crate::proton::newest_ge_here(&ctx.paths).as_ref());
    view.set_proton_status(proton_label.into());
    view.set_include_fsr4(ctx.prefs.borrow().include_fsr4);
    let (latest, others) =
        crate::proton::detect_besides_latest(&ctx.paths, &crate::proton::steam_home());
    view.set_proton_choice(
        match ctx
            .active_profile()
            .map(|p| crate::proton::as_latest_if_same(p.proton, latest.as_ref()))
        {
            Ok(ProtonChoice::LatestGe) => "latest".into(),
            Ok(ProtonChoice::Path { path }) => path.to_string_lossy().into_owned(),
            Err(_) => "".into(),
        }
        .into(),
    );
    let detected = proton_rows(&others);
    view.set_protons(ModelRc::new(VecModel::from(detected)));
    // The history is intentionally read on the UI thread as required by the screen contract.
    let prefs = ctx.prefs.borrow();
    let source = Source {
        paths: &ctx.paths,
        upstream: &prefs.upstream,
    };
    let commits = source.history(30).unwrap_or_default();
    let selected_pin = commits
        .iter()
        .find(|commit| commit.sha.starts_with(&pinned_sha))
        .map(|commit| {
            format!(
                "{} {}",
                &commit.sha[..commit.sha.len().min(7)],
                commit.title
            )
        })
        .unwrap_or(pinned_sha);
    let history: Vec<slint::SharedString> = commits
        .into_iter()
        .map(|c| format!("{} {}", &c.sha[..c.sha.len().min(7)], c.title).into())
        .collect();
    view.set_pin(selected_pin.into());
    view.set_history(ModelRc::new(VecModel::from(history)));
    drop(prefs);
    set_rows(window, ctx);
}

fn view_progress(window: &AppWindow, done: u64, total: u64) {
    let value = done
        .saturating_mul(100)
        .checked_div(total)
        .unwrap_or_default()
        .min(100) as i32;
    window
        .global::<SettingsView>()
        .set_launcher_update_progress(value);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curated_rows_follow_groups_and_default_edits_are_omitted() {
        let catalog = Catalog::builtin().unwrap();
        let mut values = SettingsValues::default();
        let game = model_rows(&catalog, &values, "Game", false);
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
        let rows = model_rows(&catalog, &values, "Advanced", false);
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
        let rows = model_rows(
            &catalog,
            &SettingsValues::default(),
            "Display and graphics",
            false,
        );
        assert!(rows.iter().any(|row| row.key == "VICTORY_OUTPUT"));
        assert!(rows.iter().any(|row| row.key == "VICTORY_FULLSCREEN"));
        assert!(!rows.iter().any(|row| row.key == "CONSOLE"));
    }

    #[test]
    fn render_size_is_a_dropdown_of_the_games_modes() {
        use slint::Model;
        let catalog = Catalog::builtin().unwrap();
        let mut values = SettingsValues::default();
        let row = |values: &SettingsValues| {
            model_rows(&catalog, values, "Display and graphics", false)
                .into_iter()
                .find(|row| row.key == "VICTORY_OUTPUT")
                .unwrap()
        };
        let shown = row(&values);
        assert_eq!(shown.kind, "choice");
        assert_eq!(shown.value, "2560 × 1440 (1440p)");
        assert_eq!(shown.options.row_count(), 6);
        apply_edit(&catalog, &mut values, "VICTORY_OUTPUT", "Game default").unwrap();
        assert_eq!(values.curated["VICTORY_OUTPUT"], "native");
        assert_eq!(row(&values).value, "Game default");
        apply_edit(&catalog, &mut values, "VICTORY_OUTPUT", "3840 × 2160 (4K)").unwrap();
        assert_eq!(values.curated["VICTORY_OUTPUT"], "3840x2160");
        assert!(apply_edit(&catalog, &mut values, "VICTORY_OUTPUT", "1234x567").is_err());
    }

    #[test]
    fn full_screen_size_offers_sizes_and_a_typed_custom_one() {
        use slint::Model;
        let catalog = Catalog::builtin().unwrap();
        let mut values = SettingsValues::default();
        let row = |values: &SettingsValues| {
            model_rows(&catalog, values, "Display and graphics", false)
                .into_iter()
                .find(|row| row.key == "VICTORY_FULLSCREEN_RES")
                .unwrap()
        };
        let shown = row(&values);
        assert_eq!(shown.kind, "choice-custom");
        assert_eq!(
            (shown.value.as_str(), shown.custom),
            ("Screen's size", false)
        );
        assert_eq!(
            shown
                .options
                .row_data(shown.options.row_count() - 1)
                .unwrap(),
            "Custom…"
        );
        apply_edit(
            &catalog,
            &mut values,
            "VICTORY_FULLSCREEN_RES",
            "3440 × 1440",
        )
        .unwrap();
        assert_eq!(values.curated["VICTORY_FULLSCREEN_RES"], "3440x1440");
        apply_edit(&catalog, &mut values, "VICTORY_FULLSCREEN_RES", "2880×1620").unwrap();
        let custom = row(&values);
        assert_eq!(values.curated["VICTORY_FULLSCREEN_RES"], "2880x1620");
        assert_eq!(
            (custom.value.as_str(), custom.custom, custom.text.as_str()),
            ("Custom…", true, "2880x1620")
        );
        assert!(apply_edit(&catalog, &mut values, "VICTORY_FULLSCREEN_RES", "wide").is_err());
        apply_edit(
            &catalog,
            &mut values,
            "VICTORY_FULLSCREEN_RES",
            "Screen's size",
        )
        .unwrap();
        assert!(!values.curated.contains_key("VICTORY_FULLSCREEN_RES"));
    }

    #[test]
    fn the_fsr4_note_shows_only_when_on_and_the_files_are_not_coming() {
        let catalog = Catalog::builtin().unwrap();
        let note = |values: &SettingsValues, ready: bool| {
            model_rows(&catalog, values, "Display and graphics", ready)
                .into_iter()
                .find(|row| row.key == "VICTORY_FSR_4K")
                .unwrap()
                .note
                .to_string()
        };
        let off = SettingsValues::default();
        assert_eq!(note(&off, false), "");
        let mut on = SettingsValues::default();
        on.curated
            .insert("VICTORY_FSR_4K".into(), "performance".into());
        assert!(!note(&on, false).is_empty());
        assert_eq!(note(&on, true), "");
    }

    #[test]
    fn advanced_validation_errors_remain_player_readable() {
        let catalog = Catalog::builtin().unwrap();
        let bad_name = settings::validate(&catalog, "bad-name", "1", true).unwrap_err();
        let reserved = settings::validate(&catalog, "WINEPREFIX", "/tmp/prefix", true).unwrap_err();
        assert_eq!(format!("{bad_name:?}"), "NotAName");
        assert_eq!(format!("{reserved:?}"), "Reserved");
    }

    #[test]
    fn proton_rows_show_detected_versions_and_warn_for_unsupported_tools() {
        crate::i18n::set_language("en");
        let path = std::path::PathBuf::from("/tmp/GE-Proton11-15");
        let steam = crate::proton::ProtonInstall {
            name: "Proton-GE Latest".into(),
            path: path.clone(),
            origin: crate::proton::ProtonOrigin::CompatTool,
            ge: Some(crate::proton::GeVersion {
                major: 11,
                minor: 15,
            }),
        };
        let steam_row = proton_row(&steam);
        assert_eq!(steam_row.label, "Proton-GE Latest");
        assert_eq!(
            steam_row.detail,
            "GE-Proton11-15 · Steam compatibility tool"
        );

        let old = crate::proton::ProtonInstall {
            name: "Proton-CachyOS".into(),
            path,
            origin: crate::proton::ProtonOrigin::CompatTool,
            ge: None,
        };
        let old_row = proton_row(&old);
        assert_eq!(old_row.detail, "Steam compatibility tool");
    }

    #[test]
    fn every_detected_proton_row_has_a_title() {
        let detected = [
            crate::proton::ProtonInstall {
                name: "GE-Proton11-15".into(),
                path: std::path::PathBuf::from("/managed/GE-Proton11-15"),
                origin: crate::proton::ProtonOrigin::Managed,
                ge: Some(crate::proton::GeVersion {
                    major: 11,
                    minor: 15,
                }),
            },
            crate::proton::ProtonInstall {
                name: "Proton Experimental".into(),
                path: std::path::PathBuf::from("/steam/Proton - Experimental"),
                origin: crate::proton::ProtonOrigin::SteamApp,
                ge: None,
            },
            crate::proton::ProtonInstall {
                name: "".into(),
                path: std::path::PathBuf::from("/compat/Proton-GE Latest"),
                origin: crate::proton::ProtonOrigin::CompatTool,
                ge: Some(crate::proton::GeVersion {
                    major: 11,
                    minor: 15,
                }),
            },
        ];
        let rows = proton_rows(&detected);
        assert_eq!(rows.len(), detected.len());
        assert!(rows.iter().all(|row| !row.label.trim().is_empty()));
        assert_eq!(rows[2].label, "Proton-GE Latest");
    }
}
