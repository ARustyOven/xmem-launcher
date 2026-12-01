//! The progress page (ui/launch.slint, LaunchView) for builds, shader preparation and game starts. Owned by wave task 2B.
use std::rc::Rc;

use launcher_ui::AppWindow;

use crate::app::AppContext;

pub fn install(window: &AppWindow, ctx: &Rc<AppContext>) {
    let _ = (window, ctx);
}
