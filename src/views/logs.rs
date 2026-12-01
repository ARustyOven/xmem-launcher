//! Logs page: list, read tails and export off the UI thread.
use launcher_ui::{AppWindow, LogRow, LogsView};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::rc::Rc;

use crate::app::AppContext;
use crate::events::Event;

fn human_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let units = ["KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    for unit in units {
        value /= 1024.0;
        if value < 1024.0 {
            return format!("{value:.1} {unit}");
        }
    }
    format!("{value:.1} PiB")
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
                            title: log.title.clone().into(),
                            when: crate::logbook::format_time(log.modified).into(),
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
                Err(error) => view.set_status(format!("Could not load logs: {error:#}").into()),
            }
        });
    });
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
                        Err(error) => {
                            view.set_output(format!("Could not read log: {error:#}").into())
                        }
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
                .set_status("Saving logs…".into());
        }
        std::thread::spawn(move || {
            let result = crate::logbook::save_all(&paths, &destination);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(window) = weak.upgrade() {
                    let message = match result {
                        Ok(()) => format!("Saved logs to {}", destination.display()),
                        Err(error) => format!("Could not save logs: {error:#}"),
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
