//! Profiles screen and the header's profile switcher.
use anyhow::{Result, ensure};
use launcher_ui::{AppWindow, BackupRow, ProfileRow, ProfilesView};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::app::AppContext;
use crate::backups::{self, Backup, BackupKind};
use crate::events::{Event, JobKind, Outcome};
use crate::jobs::JobId;
use crate::profiles::{Profile, ProfileId, ProtonChoice};

const COLOURS: [&str; 6] = [
    "#ff3d9a", "#7b5cff", "#ff8a3d", "#b8a9ff", "#5ec8ff", "#ffd166",
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProfileModel {
    id: String,
    name: String,
    colour: String,
    initial: String,
    playing: bool,
    /// The row's second line: "In use" for the active profile, else its console.
    detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BackupModel {
    path: PathBuf,
    when: String,
    date: String,
    what: String,
    size: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Switch,
    Delete,
    #[cfg(test)]
    Restore,
}

fn action_allowed(action: Action, busy: bool, is_active: bool, profile_count: usize) -> bool {
    match action {
        Action::Switch => !busy && !is_active,
        Action::Delete => !busy && profile_count > 1,
        #[cfg(test)]
        Action::Restore => !busy,
    }
}

fn profile_model(
    profile: &Profile,
    active: &ProfileId,
    catalog: &crate::settings::Catalog,
) -> ProfileModel {
    let playing = &profile.id == active;
    let detail = if playing {
        crate::i18n::t("In use")
    } else {
        console_label(profile, catalog)
            .map(|console| crate::i18n::tf("{console} profile", &[("console", &console)]))
            .unwrap_or_default()
    };
    ProfileModel {
        id: profile.id.as_str().into(),
        name: profile.name.clone(),
        colour: valid_colour(&profile.colour).unwrap_or(COLOURS[0]).into(),
        initial: profile
            .name
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string(),
        playing,
        detail,
    }
}

/// The profile's CONSOLE choice, by its label ("Series S").
fn console_label(profile: &Profile, catalog: &crate::settings::Catalog) -> Option<String> {
    let setting = catalog.get("CONSOLE")?;
    let value = profile
        .settings
        .curated
        .get("CONSOLE")
        .unwrap_or(&setting.default);
    let index = setting.choices.iter().position(|c| c == value)?;
    setting.choice_labels.get(index).cloned()
}

fn valid_colour(value: &str) -> Option<&'static str> {
    COLOURS.iter().copied().find(|colour| *colour == value)
}

fn format_size(bytes: u64) -> String {
    crate::i18n::format_bytes(bytes)
}

fn format_local_time(epoch: i64) -> String {
    // The launcher targets Linux. localtime_r uses the process locale/timezone without a dependency.
    let time = epoch as libc::time_t;
    // SAFETY: tm is initialized by localtime_r, which writes a complete struct on success.
    unsafe {
        let mut tm = std::mem::zeroed::<libc::tm>();
        if libc::localtime_r(&time, &mut tm).is_null() {
            return epoch.to_string();
        }
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min
        )
    }
}

fn row_from_backup(backup: &Backup) -> BackupModel {
    BackupModel {
        path: backup.path.clone(),
        when: crate::i18n::relative_time(backup.created),
        date: format_local_time(backup.created),
        what: match backup.kind {
            BackupKind::Full => player_message("Prefix and saves"),
            BackupKind::Saves => player_message("Saves only"),
        },
        size: format_size(backup.bytes),
    }
}

fn tree_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    std::fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| tree_size(&entry.path()))
        .sum()
}

fn profile_size_message(profile: &crate::paths::ProfilePaths, bytes: u64) -> String {
    if !profile.prefix().exists() && !profile.game_data().exists() {
        player_message("Not created yet")
    } else {
        crate::i18n::fill(
            &player_message("{size} on disk"),
            "size",
            &format_size(bytes),
        )
    }
}

fn slint_profiles(rows: &[ProfileModel]) -> ModelRc<ProfileRow> {
    ModelRc::new(VecModel::from(
        rows.iter()
            .map(|row| ProfileRow {
                id: row.id.clone().into(),
                name: row.name.clone().into(),
                colour: crate::app::parse_colour(&row.colour).unwrap(),
                initial: row.initial.clone().into(),
                playing: row.playing,
                detail: row.detail.clone().into(),
            })
            .collect::<Vec<_>>(),
    ))
}

fn slint_backups(rows: &[BackupModel]) -> ModelRc<BackupRow> {
    ModelRc::new(VecModel::from(
        rows.iter()
            .map(|row| BackupRow {
                path: row.path.to_string_lossy().into_owned().into(),
                when: row.when.clone().into(),
                date: row.date.clone().into(),
                what: crate::i18n::t(&row.what).into(),
                size: row.size.clone().into(),
            })
            .collect::<Vec<_>>(),
    ))
}

fn refresh(
    window: &AppWindow,
    ctx: &AppContext,
    selected: Option<&ProfileId>,
) -> Result<Vec<Profile>> {
    let global = window.global::<ProfilesView>();
    let profiles = ctx.profiles().list()?;
    let active = ctx.active_profile()?.id;
    let rows: Vec<_> = profiles
        .iter()
        .map(|p| profile_model(p, &active, &ctx.catalog))
        .collect();
    let selected_index = selected
        .and_then(|id| profiles.iter().position(|p| &p.id == id))
        .or_else(|| profiles.iter().position(|p| p.id == active))
        .unwrap_or(0);
    global.set_profile_rows(slint_profiles(&rows));
    global.set_switcher_rows(slint_profiles(&rows));
    global.set_selected_index(selected_index as i32);
    global.set_busy(ctx.jobs.busy());
    global.set_active_id(active.as_str().into());
    if let Some(profile) = profiles.get(selected_index) {
        global.set_selected_id(profile.id.as_str().into());
        global.set_steam_added(crate::steam::is_added(&profile.id).unwrap_or(false));
        global.set_selected_name(profile.name.clone().into());
        global.set_selected_colour(profile.colour.clone().into());
        global.set_game_files(
            profile
                .game_dir
                .as_ref()
                .map(|p| crate::views::home::short_path(p))
                .unwrap_or_else(|| player_message("Not set"))
                .into(),
        );
        global.set_proton_name(
            match &profile.proton {
                ProtonChoice::LatestGe => player_message("Latest GE-Proton"),
                ProtonChoice::Path { path } => path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            }
            .into(),
        );
        let backups = backups::list(&ctx.paths, &profile.id)?
            .iter()
            .map(row_from_backup)
            .collect::<Vec<_>>();
        global.set_backup_rows(slint_backups(&backups));
    } else {
        global.set_selected_id("".into());
        global.set_steam_added(false);
        global.set_selected_name("".into());
        global.set_backup_rows(slint_backups(&[]));
    }
    Ok(profiles)
}

fn refresh_size(window: &AppWindow, ctx: &AppContext, profile: &Profile) {
    let weak = window.as_weak();
    let paths = ctx.paths.clone();
    let id = profile.id.clone();
    window
        .global::<ProfilesView>()
        .set_state_size(player_message("Calculating…").into());
    std::thread::spawn(move || {
        let profile = paths.profile(&id);
        if !profile.prefix().exists() && !profile.game_data().exists() {
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(window) = weak.upgrade() {
                    window
                        .global::<ProfilesView>()
                        .set_state_size(profile_size_message(&profile, 0).into());
                }
            });
            return;
        }
        let bytes = tree_size(&profile.prefix()).saturating_add(tree_size(&profile.game_data()));
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(window) = weak.upgrade() {
                window
                    .global::<ProfilesView>()
                    .set_state_size(profile_size_message(&profile, bytes).into());
            }
        });
    });
}

fn player_message(text: &str) -> String {
    crate::i18n::t(text)
}

pub fn install(window: &AppWindow, ctx: &Rc<AppContext>) {
    let global = window.global::<ProfilesView>();
    let _ = refresh(window, ctx, None);
    if let Ok(profile) = ctx.active_profile() {
        refresh_size(window, ctx, &profile);
    }

    let weak = window.as_weak();
    let steam_ctx = ctx.clone();
    global.on_toggle_steam(move || {
        let Some(w) = weak.upgrade() else { return };
        let id = w.global::<ProfilesView>().get_selected_id().to_string();
        let Some(id) = ProfileId::parse(&id) else {
            return;
        };
        let result = if crate::steam::is_added(&id).unwrap_or(false) {
            crate::steam::remove(&id)
        } else {
            crate::steam::add(&id)
        };
        w.global::<ProfilesView>().set_status(
            result
                .map_or_else(
                    |e| player_message(&e.to_string()),
                    |_| player_message("Restart Steam to see the tile."),
                )
                .into(),
        );
        let _ = refresh(&w, &steam_ctx, Some(&id));
    });

    let weak = window.as_weak();
    let context = ctx.clone();
    global.on_select_profile(move |index| {
        if let Some(window) = weak.upgrade() {
            let id = window
                .global::<ProfilesView>()
                .get_profile_rows()
                .row_data(index as usize)
                .map(|r| r.id.to_string());
            if let Some(id) = id.and_then(|s| ProfileId::parse(&s)) {
                let _ = refresh(&window, &context, Some(&id));
                if let Ok(p) = context.profiles().load(&id) {
                    refresh_size(&window, &context, &p);
                }
            }
        }
    });

    let weak = window.as_weak();
    let context = ctx.clone();
    global.on_create_profile(move |name| {
        if let Some(window) = weak.upgrade() {
            if name.is_empty() {
                window.global::<ProfilesView>().set_creating(true);
                return;
            }
            let name = name.trim();
            if name.is_empty() {
                window
                    .global::<ProfilesView>()
                    .set_status(player_message("Enter a profile name.").into());
                return;
            }
            match context.profiles().create(name) {
                Ok(profile) => {
                    window.global::<ProfilesView>().set_creating(false);
                    let _ = refresh(&window, &context, Some(&profile.id));
                }
                Err(e) => window
                    .global::<ProfilesView>()
                    .set_status(player_message(&e.to_string()).into()),
            }
        }
    });

    let weak = window.as_weak();
    let context = ctx.clone();
    global.on_rename_profile(move |name| {
        if let Some(window) = weak.upgrade() {
            let global = window.global::<ProfilesView>();
            let id = global.get_selected_id().to_string();
            if let (Some(id), false) = (ProfileId::parse(&id), context.jobs.busy()) {
                match context.profiles().load(&id).and_then(|mut p| { p.name = name.trim().to_string(); ensure!(!p.name.is_empty(), "Enter a profile name."); context.profiles().save(&p)?; Ok(p) }) {
                    Ok(p) => { global.set_renaming(false); let _ = refresh(&window, &context, Some(&p.id)); if context.active_profile().is_ok_and(|active| active.id == p.id) { context.show_profile(&p); } }
                    Err(e) => global.set_status(player_message(&e.to_string()).into()),
                }
            } else { global.set_status(player_message("Profiles cannot be changed while a game or other exclusive task is running.").into()); }
        }
    });

    let weak = window.as_weak();
    let context = ctx.clone();
    global.on_choose_colour(move |colour| {
        if let Some(window) = weak.upgrade() {
            if valid_colour(&colour).is_none() { return; }
            let global = window.global::<ProfilesView>();
            if context.jobs.busy() { global.set_status(player_message("Profiles cannot be changed while a game or other exclusive task is running.").into()); return; }
            let id = global.get_selected_id().to_string();
            if let Some(id) = ProfileId::parse(&id) {
                match context.profiles().load(&id).and_then(|mut p| { p.colour = colour.to_string(); context.profiles().save(&p)?; Ok(p) }) {
                    Ok(p) => { let _ = refresh(&window, &context, Some(&p.id)); if p.id == context.prefs.borrow().active_profile.clone().unwrap_or_else(ProfileId::default_id) { context.show_profile(&p); } }
                    Err(e) => global.set_status(player_message(&e.to_string()).into()),
                }
            }
        }
    });

    let weak = window.as_weak();
    let context = ctx.clone();
    global.on_switch_profile(move |id| {
        if let Some(window) = weak.upgrade() {
            let global = window.global::<ProfilesView>();
            let id = match ProfileId::parse(&id) { Some(id) => id, None => return };
            let active = context.active_profile().is_ok_and(|profile| profile.id == id);
            if active {
                return;
            }
            if !action_allowed(Action::Switch, context.jobs.busy(), active, 0) {
                global.set_status(player_message("A profile cannot be switched while a game or other exclusive task is running.").into()); return;
            }
            match context.profiles().load(&id).and_then(|profile| {
                context.prefs.borrow_mut().active_profile = Some(id.clone());
                context.save_prefs()?;
                Ok(profile)
            }) {
                Ok(profile) => { context.show_profile(&profile); let _ = refresh(&window, &context, Some(&id)); refresh_size(&window, &context, &profile); global.set_status("".into()); }
                Err(e) => global.set_status(player_message(&e.to_string()).into()),
            }
        }
    });

    let weak = window.as_weak();
    let context = ctx.clone();
    global.on_backup_now(move |saves_only| {
        if let Some(window) = weak.upgrade() {
            if context.jobs.busy() {
                window.global::<ProfilesView>().set_status(
                    player_message(
                        "A backup cannot start while a game or other exclusive task is running.",
                    )
                    .into(),
                );
                return;
            }
            let id = match context.active_profile() {
                Ok(p) => p.id,
                Err(e) => {
                    window
                        .global::<ProfilesView>()
                        .set_status(player_message(&e.to_string()).into());
                    return;
                }
            };
            let paths = context.paths.clone();
            let profile = id.clone();
            let kind = if saves_only {
                BackupKind::Saves
            } else {
                BackupKind::Full
            };
            let _ = context.jobs.spawn(
                JobKind::Backup,
                context.sink.clone(),
                move |job, sink, cancel| {
                    backups::create(&paths, &profile, kind, job, sink, cancel)?;
                    Ok(Outcome::Done)
                },
            );
            let _ = refresh(&window, &context, Some(&id));
        }
    });

    let weak = window.as_weak();
    let context = ctx.clone();
    global.on_import_backup(move || {
        if let Some(window) = weak.upgrade() {
            if context.jobs.busy() {
                window.global::<ProfilesView>().set_status(player_message("A backup cannot be imported while a game or other exclusive task is running.").into());
                return;
            }
            let Some(path) = rfd::FileDialog::new()
                .add_filter("Backup archive", &["zst"])
                .pick_file()
            else {
                return;
            };
            let id = match context.active_profile() {
                Ok(p) => p.id,
                Err(e) => {
                    window
                        .global::<ProfilesView>()
                        .set_status(player_message(&e.to_string()).into());
                    return;
                }
            };
            let paths = context.paths.clone();
            if context.jobs.spawn(JobKind::Backup, context.sink.clone(), move |_, _, _| {
                backups::import(&paths, &id, &path)?;
                Ok(Outcome::Done)
            }).is_none() {
                window.global::<ProfilesView>().set_status(player_message("A backup cannot be imported while a game or other exclusive task is running.").into());
            }
        }
    });

    let weak = window.as_weak();
    let context = ctx.clone();
    global.on_export_backup(move |index| {
        if let Some(window) = weak.upgrade() {
            if context.jobs.busy() {
                window.global::<ProfilesView>().set_status(player_message("A backup cannot be exported while a game or other exclusive task is running.").into());
                return;
            }
            let id = match context.active_profile() {
                Ok(p) => p.id,
                Err(_) => return,
            };
            let Ok(rows) = backups::list(&context.paths, &id) else {
                return;
            };
            let Some(backup) = rows.get(index as usize) else {
                return;
            };
            let Some(path) = rfd::FileDialog::new()
                .set_file_name(backup.path.file_name().unwrap_or_default().to_string_lossy())
                .save_file()
            else {
                return;
            };
            let backup = backup.clone();
            if context.jobs.spawn(JobKind::Backup, context.sink.clone(), move |_, _, _| {
                backups::export(&backup, &path)?;
                Ok(Outcome::Done)
            }).is_none() {
                window.global::<ProfilesView>().set_status(player_message("A backup cannot be exported while a game or other exclusive task is running.").into());
            }
        }
    });

    let pending = Rc::new(RefCell::new(None::<Backup>));
    let weak = window.as_weak();
    let context = ctx.clone();
    let pending_restore = pending.clone();
    global.on_request_restore(move |index| {
        if let Some(window) = weak.upgrade() {
            if context.jobs.busy() { window.global::<ProfilesView>().set_status(player_message("A backup cannot be restored while a game or other exclusive task is running.").into()); return; }
            let id = match context.active_profile() { Ok(p) => p.id, Err(_) => return };
            if let Ok(rows) = backups::list(&context.paths, &id)
                && let Some(backup) = rows.get(index as usize)
            {
                *pending_restore.borrow_mut() = Some(backup.clone());
                let view = window.global::<ProfilesView>();
                view.set_confirm_restore(true); view.set_confirm_visible(true); view.set_confirm_title(player_message("Restore backup?").into());
                view.set_confirm_body(player_message("This replaces the selected profile's matching prefix and save data with the backup contents.").into());
            }
        }
    });

    let pending_delete = Rc::new(RefCell::new(None::<(JobId, ProfileId, ProfileId, bool)>));
    // The profile shown when Delete was pressed. Confirm deletes exactly this one, whatever the list shows by then.
    let delete_target = Rc::new(RefCell::new(None::<ProfileId>));
    let weak = window.as_weak();
    let context = ctx.clone();
    let ask_delete = delete_target.clone();
    global.on_delete_profile(move || {
        if let Some(window) = weak.upgrade() {
            let view = window.global::<ProfilesView>();
            if context.jobs.busy() { view.set_status(player_message("A profile cannot be deleted while a game or other exclusive task is running.").into()); return; }
            let Some(id) = ProfileId::parse(view.get_selected_id().as_ref()) else { return; };
            *ask_delete.borrow_mut() = Some(id);
            view.set_confirm_restore(false); view.set_confirm_visible(true); view.set_confirm_title(player_message("Delete profile?").into());
            view.set_confirm_body(player_message("The profile will be backed up before it is removed.").into());
        }
    });

    let weak = window.as_weak();
    let context = ctx.clone();
    let pending_duplicate = Rc::new(RefCell::new(None::<(ProfileId, String, bool)>));
    let ask_duplicate = pending_duplicate.clone();
    global.on_duplicate_profile(move |with_state| {
        if let Some(window) = weak.upgrade() {
            let view = window.global::<ProfilesView>();
            let id = match ProfileId::parse(view.get_selected_id().as_ref()) {
                Some(id) => id,
                None => return,
            };
            if context.jobs.busy() {
                view.set_status(player_message("A profile cannot be duplicated while a game or other exclusive task is running.").into());
                return;
            }
            let name = crate::i18n::tf(
                "{name} copy",
                &[("name", view.get_selected_name().as_str())],
            );
            *ask_duplicate.borrow_mut() = Some((id, name, with_state));
            view.set_confirm_restore(false);
            view.set_confirm_duplicate(true);
            view.set_confirm_visible(true);
            view.set_confirm_title(player_message("Duplicate with prefix and saves?").into());
            view.set_confirm_body(player_message("The new profile receives a copy of this profile's Proton prefix and saves.").into());
        }
    });

    let weak = window.as_weak();
    let context = ctx.clone();
    let restore_pending = pending.clone();
    let delete_pending = pending_delete.clone();
    let duplicate_pending = pending_duplicate.clone();
    let confirm_delete = delete_target.clone();
    global.on_confirm_action(move || {
        if let Some(window) = weak.upgrade() {
            let view = window.global::<ProfilesView>();
            view.set_confirm_visible(false);
            if let Some((id, name, with_state)) = duplicate_pending.borrow_mut().take() {
                if context.jobs.busy() { view.set_status(player_message("A profile cannot be duplicated while a game or other exclusive task is running.").into()); return; }
                let paths = context.paths.clone();
                if context.jobs.spawn(JobKind::Backup, context.sink.clone(), move |_, _, _| {
                    crate::profiles::ProfileStore { paths: &paths }.duplicate(&id, &name, with_state)?;
                    Ok(Outcome::Done)
                }).is_none() { view.set_status(player_message("A profile cannot be duplicated while a game or other exclusive task is running.").into()); }
            } else if view.get_confirm_restore() {
                let Some(backup) = restore_pending.borrow_mut().take() else { return; };
                let paths = context.paths.clone(); let work_backup = backup.clone();
                if let Some(job) = context.jobs.spawn(JobKind::Restore, context.sink.clone(), move |job, sink, cancel| {
                    backups::restore(&paths, &work_backup, job, sink, cancel)?; Ok(Outcome::Done)
                }) {
                    let _ = refresh(&window, &context, Some(&backup.profile));
                    view.set_progress_text(player_message("Restoring backup…").into()); view.set_progress_value(0);
                    let _ = job;
                } else { view.set_status(player_message("A backup cannot be restored while a game or other exclusive task is running.").into()); }
            } else {
                // Take the profile chosen when Delete was pressed. (Refreshing first used to reselect the active
                // profile, so confirming deleted that one instead.)
                let Some(id) = confirm_delete.borrow_mut().take() else { return; };
                if context.jobs.busy() { view.set_status(player_message("A profile cannot be deleted while a game or other exclusive task is running.").into()); return; }
                let Ok(profiles) = refresh(&window, &context, Some(&id)) else { return; };
                if !profiles.iter().any(|p| p.id == id) { return; }
                if !action_allowed(Action::Delete, false, false, profiles.len()) { view.set_status(player_message("The last profile cannot be deleted.").into()); return; }
                let next = profiles.iter().find(|p| p.id != id).map(|p| p.id.clone()).unwrap();
                let was_active = context.active_profile().is_ok_and(|profile| profile.id == id);
                let paths = context.paths.clone(); let profile_store_id = id.clone();
                let Some(job) = context.jobs.spawn(JobKind::Backup, context.sink.clone(), move |_, _, _| {
                    crate::profiles::ProfileStore { paths: &paths }.delete(&profile_store_id)?;
                    Ok(Outcome::Done)
                }) else { view.set_status(player_message("A profile cannot be deleted while a game or other exclusive task is running.").into()); return; };
                *delete_pending.borrow_mut() = Some((job, id, next, was_active));
                view.set_progress_text(player_message("Backing up profile before deletion…").into());
            }
        }
    });

    let weak = window.as_weak();
    let cancel_delete = delete_target.clone();
    global.on_cancel_confirm(move || {
        cancel_delete.borrow_mut().take();
        if let Some(window) = weak.upgrade() {
            window.global::<ProfilesView>().set_confirm_visible(false);
        }
    });

    let weak = window.as_weak();
    global.on_manage_profiles(move || {
        if let Some(window) = weak.upgrade() {
            window
                .global::<launcher_ui::Shell>()
                .set_page(launcher_ui::Page::Profiles);
        }
    });

    let weak = window.as_weak();
    let context = ctx.clone();
    let pending_restore = pending.clone();
    let pending_delete = pending_delete.clone();
    crate::ui_events::subscribe(move |event| {
        if let Some(window) = weak.upgrade() {
            match event {
                Event::Progress { done, total, .. } => {
                    let view = window.global::<ProfilesView>();
                    view.set_progress_value(
                        done.saturating_mul(100)
                            .checked_div(*total)
                            .unwrap_or(0)
                            .min(100) as i32,
                    );
                    if *total == 0 {
                        view.set_progress_text(
                            crate::i18n::tf("Working… {size}", &[("size", &format_size(*done))])
                                .into(),
                        );
                    }
                }
                Event::Finished { job, outcome } => {
                    if let Some((pending_job, deleted, next, was_active)) =
                        pending_delete.borrow_mut().take()
                    {
                        if *job == pending_job {
                            if *outcome == Outcome::Done {
                                let _ = context.profiles().load(&next).map(|p| {
                                    if was_active {
                                        context.prefs.borrow_mut().active_profile =
                                            Some(next.clone());
                                        let _ = context.save_prefs();
                                        context.show_profile(&p);
                                    }
                                });
                            }
                            let _ = refresh(&window, &context, None);
                            window.global::<ProfilesView>().set_progress_text("".into());
                        } else {
                            *pending_delete.borrow_mut() =
                                Some((pending_job, deleted, next, was_active));
                        }
                    }
                    if matches!(
                        event,
                        Event::Finished {
                            outcome: Outcome::Done,
                            ..
                        }
                    ) {
                        if pending_restore.borrow().is_some() {
                            pending_restore.borrow_mut().take();
                        }
                        if let Ok(profile) = context.active_profile() {
                            let _ = refresh(&window, &context, Some(&profile.id));
                            refresh_size(&window, &context, &profile);
                        }
                    }
                    let view = window.global::<ProfilesView>();
                    view.set_busy(context.jobs.busy());
                    if let Event::Finished {
                        outcome: Outcome::Failed { message, .. },
                        ..
                    } = event
                    {
                        view.set_status(player_message(message).into());
                    }
                    if let Event::Finished {
                        outcome: Outcome::Done,
                        ..
                    } = event
                    {
                        view.set_progress_text("".into());
                        view.set_status("".into());
                    }
                }
                Event::Started { kind, .. } => {
                    window
                        .global::<ProfilesView>()
                        .set_busy(crate::jobs::exclusive(*kind));
                    if crate::jobs::exclusive(*kind) {
                        window.global::<ProfilesView>().set_status(
                            player_message("Profile actions are unavailable while a game or backup task is running.").into(),
                        );
                    }
                }
                _ => {}
            }
        }
    });

    // ProfileChip uses the same profile-switch callback, with a separate global route.
    let _ = refresh(window, ctx, None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::Profile;

    #[test]
    fn formats_sizes_at_binary_boundaries() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1024), "1.0 KB");
        assert_eq!(format_size(1024 * 1024), "1.0 MB");
    }

    #[test]
    fn tree_size_counts_regular_files_without_following_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("state");
        let outside = temp.path().join("outside");
        std::fs::create_dir_all(root.join("prefix")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("prefix/save"), b"12345").unwrap();
        std::fs::write(outside.join("large"), vec![0u8; 4096]).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();
        assert_eq!(tree_size(&root), 5);
    }

    #[test]
    fn not_created_only_when_neither_prefix_nor_saves_exist() {
        let temp = tempfile::tempdir().unwrap();
        let paths = crate::paths::ProfilePaths {
            root: temp.path().join("profile"),
        };
        assert_eq!(profile_size_message(&paths, 0), "Not created yet");

        // Saves restored from a saves-only backup count, even before Proton makes the prefix.
        std::fs::create_dir_all(paths.game_data()).unwrap();
        std::fs::write(paths.game_data().join("save.dat"), b"save").unwrap();
        assert_eq!(profile_size_message(&paths, 4), "4 B on disk");

        std::fs::create_dir_all(paths.prefix()).unwrap();
        assert_eq!(profile_size_message(&paths, 4), "4 B on disk");
    }

    #[test]
    fn formats_epoch_in_local_time() {
        let formatted = format_local_time(0);
        assert_eq!(formatted.len(), 16);
        assert_eq!(&formatted[4..5], "-");
        assert_eq!(&formatted[7..8], "-");
        assert_eq!(&formatted[10..11], " ");
        assert_eq!(&formatted[13..14], ":");
    }

    #[test]
    fn profile_and_backup_rows_and_action_rules() {
        let profile = Profile::new(ProfileId::default_id(), "Player");
        let catalog = crate::settings::Catalog::builtin().unwrap();
        let row = profile_model(&profile, &ProfileId::default_id(), &catalog);
        assert_eq!(row.initial, "P");
        assert!(row.playing);
        assert_eq!(row.detail, "In use");
        let mut couch = Profile::new(ProfileId::parse("p-1a2b3c4d").unwrap(), "Couch");
        couch
            .settings
            .curated
            .insert("CONSOLE".into(), "series-s".into());
        let row = profile_model(&couch, &ProfileId::default_id(), &catalog);
        assert!(!row.playing);
        assert_eq!(row.detail, "Series S profile");
        assert_eq!(row.colour, "#ff3d9a");
        assert!(action_allowed(Action::Switch, false, false, 2));
        assert!(!action_allowed(Action::Switch, true, false, 2));
        assert!(!action_allowed(Action::Switch, false, true, 2));
        assert!(action_allowed(Action::Delete, false, false, 2));
        assert!(!action_allowed(Action::Delete, false, false, 1));
        assert!(!action_allowed(Action::Delete, true, false, 2));
        assert!(action_allowed(Action::Restore, false, false, 1));
        assert!(!action_allowed(Action::Restore, true, false, 1));
        let backup = Backup {
            profile: ProfileId::default_id(),
            kind: BackupKind::Saves,
            created: 0,
            bytes: 1024,
            path: "backup.tar.zst".into(),
        };
        let backup_row = row_from_backup(&backup);
        assert_eq!(backup_row.what, "Saves only");
        assert_eq!(backup_row.size, "1.0 KB");
    }
}
