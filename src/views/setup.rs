//! The first-run wizard (ui/setup.slint, SetupView). Owned by wave task 2A.
use std::rc::Rc;

use launcher_ui::AppWindow;

use crate::app::AppContext;

pub fn install(window: &AppWindow, ctx: &Rc<AppContext>) {
    let _ = (window, ctx);
}
