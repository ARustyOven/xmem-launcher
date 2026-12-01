//! Logs page: list, read tails and export off the UI thread.
use launcher_ui::{AppWindow, LogRow, LogsView};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::rc::Rc;

use crate::app::AppContext;
use crate::events::Event;

fn human_size(bytes: u64) -> String {
    crate::i18n::format_bytes(bytes)
}

fn refresh(weak: slint::Weak<AppWindow>, paths: crate::paths::Paths) {
    std::thread::spawn(move || {
        let _ = crate::logbook::prune(&paths, 50);
        let result = crate::logbook::list(&paths);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(window) = weak.upgrade() else {
                return;
            };
            let view = window.global::<LogsView>();
            match result {
                Ok(logs) => {
                    let selected = view.get_selected_key().to_string();
                    let rows: Vec<LogRow> = logs
                        .iter()
                        .map(|log| LogRow {
                            key: log.path.to_string_lossy().into_owned().into(),
                            title: friendly_title(&log.title).into(),
                            when: format!(
                                "{} · {}",
                                crate::i18n::relative_time(log.modified),
                                local_time(log.modified)
                            )
                            .into(),
                            size: human_size(log.bytes).into(),
                        })
                        .collect();
                    let next = if rows.iter().any(|row| row.key == selected) {
                        selected
                    } else {
                        rows.first()
                            .map(|row| row.key.to_string())
                            .unwrap_or_default()
                    };
                    view.set_rows(ModelRc::new(VecModel::from(rows)));
                    view.set_selected_key(next.clone().into());
                    view.set_status(SharedString::default());
                    if next.is_empty() {
                        view.set_output(SharedString::default());
                    } else {
                        view.invoke_select(next.into());
                    }
                }
                Err(error) => view.set_status(
                    crate::i18n::tf(
                        "Could not load logs: {error}",
                        &[("error", &format!("{error:#}"))],
                    )
                    .into(),
                ),
            }
        });
    });
}

fn friendly_title(raw: &str) -> String {
    let (profile, name) = raw
        .split_once(" · ")
        .map_or((None, raw), |(p, n)| (Some(p), n));
    let stem = name.strip_suffix(".log").unwrap_or(name);
    let kind = stem.split('-').next().unwrap_or(stem);
    let label = match kind {
        "build" => "Build",
        "play" => "Play",
        "shaders" => "Shaders",
        "launcher" | "update" => "Launcher update",
        "proton" => "Proton download",
        "backup" => "Backup",
        "restore" => "Restore",
        _ => "Log",
    };
    let label = crate::i18n::t(label);
    profile.map_or_else(|| label.clone(), |profile| format!("{label} · {profile}"))
}

fn local_time(seconds: i64) -> String {
    let timestamp = seconds as libc::time_t;
    let mut tm = std::mem::MaybeUninit::<libc::tm>::uninit();
    if unsafe { libc::localtime_r(&timestamp, tm.as_mut_ptr()) }.is_null() {
        return seconds.to_string();
    }
    let tm = unsafe { tm.assume_init() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min
    )
}

pub fn install(window: &AppWindow, ctx: &Rc<AppContext>) {
    let weak = window.as_weak();
    let paths = ctx.paths.clone();
    let refresh_paths = paths.clone();
    window
        .global::<LogsView>()
        .on_refresh(move || refresh(weak.clone(), refresh_paths.clone()));

    let weak = window.as_weak();
    window.global::<LogsView>().on_select(move |key| {
        let path = std::path::PathBuf::from(key.to_string());
        let weak = weak.clone();
        std::thread::spawn(move || {
            let result = crate::logbook::read_tail(&path, 256 * 1024);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(window) = weak.upgrade() {
                    let view = window.global::<LogsView>();
                    match result {
                        Ok(text) => view.set_output(text.into()),
                        Err(error) => view.set_output(
                            crate::i18n::tf(
                                "Could not read log: {error}",
                                &[("error", &format!("{error:#}"))],
                            )
                            .into(),
                        ),
                    }
                }
            });
        });
    });

    let weak = window.as_weak();
    let save_paths = paths.clone();
    window.global::<LogsView>().on_save_all(move || {
        let Some(destination) = rfd::FileDialog::new()
            .set_file_name(format!(
                "xmem-launcher-logs-{}.zip",
                crate::builder::utc_timestamp()
            ))
            .add_filter("ZIP archive", &["zip"])
            .save_file()
        else {
            return;
        };
        let weak = weak.clone();
        let paths = save_paths.clone();
        if let Some(window) = weak.upgrade() {
            window
                .global::<LogsView>()
                .set_status(crate::i18n::t("Saving logs…").into());
        }
        std::thread::spawn(move || {
            let result = crate::logbook::save_all(&paths, &destination);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(window) = weak.upgrade() {
                    let message = match result {
                        Ok(()) => crate::i18n::tf(
                            "Saved logs to {path}",
                            &[("path", &destination.display().to_string())],
                        ),
                        Err(error) => crate::i18n::tf(
                            "Could not save logs: {error}",
                            &[("error", &format!("{error:#}"))],
                        ),
                    };
                    window.global::<LogsView>().set_status(message.into());
                }
            });
        });
    });

    let weak = window.as_weak();
    let event_paths = paths.clone();
    crate::ui_events::subscribe(move |event| {
        if matches!(event, Event::Started { .. } | Event::Finished { .. }) {
            refresh(weak.clone(), event_paths.clone());
        }
    });
    refresh(window.as_weak(), paths);
}

#[cfg(test)]
mod tests {
    use super::friendly_title;

    #[test]
    fn log_titles_show_job_kind_and_profile_without_filename() {
        assert_eq!(friendly_title("play-20261201-120000.log"), "Play");
        assert_eq!(
            friendly_title("Player 1 · play-20261201-120000.log"),
            "Play · Player 1"
        );
        assert_eq!(friendly_title("build-20261201-120000.log"), "Build");
    }
}
