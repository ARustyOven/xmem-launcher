//! Gamepad navigation, based on Longshot Launcher's `src/controller.rs` (GPL-3.0-or-later).
//! Directions dispatch Tab/Backtab so Slint's existing focus order remains in control.

use std::{
    thread,
    time::{Duration, Instant},
};

use gilrs::{Axis, Button, EventType, GilrsBuilder};
use launcher_ui::{AppWindow, Ink, Page, Shell};
use slint::{
    ComponentHandle,
    platform::{Key, WindowEvent},
};

const POLL: Duration = Duration::from_millis(12);
const INITIAL_REPEAT: Duration = Duration::from_millis(400);
const REPEAT: Duration = Duration::from_millis(90);
const DEADZONE: f32 = 0.6;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Input {
    South,
    East,
    LeftShoulder,
    RightShoulder,
    Start,
    DpadUp,
    DpadDown,
    DpadLeft,
    DpadRight,
    StickX(f32),
    StickY(f32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Action {
    Select,
    Back,
    PreviousPage,
    NextPage,
    Home,
    Up,
    Down,
    Left,
    Right,
}

/// Pure mapping from one active gamepad input to a launcher action.
fn map_input(input: Input) -> Option<Action> {
    match input {
        Input::South => Some(Action::Select),
        Input::East => Some(Action::Back),
        Input::LeftShoulder => Some(Action::PreviousPage),
        Input::RightShoulder => Some(Action::NextPage),
        Input::Start => Some(Action::Home),
        Input::DpadUp => Some(Action::Up),
        Input::DpadDown => Some(Action::Down),
        Input::DpadLeft => Some(Action::Left),
        Input::DpadRight => Some(Action::Right),
        Input::StickX(value) if value < -DEADZONE => Some(Action::Left),
        Input::StickX(value) if value > DEADZONE => Some(Action::Right),
        Input::StickY(value) if value < -DEADZONE => Some(Action::Up),
        Input::StickY(value) if value > DEADZONE => Some(Action::Down),
        _ => None,
    }
}

fn current_input(gilrs: &gilrs::Gilrs) -> Option<Input> {
    let mut axes = None;
    for (_, pad) in gilrs.gamepads() {
        if !pad.is_connected() {
            continue;
        }
        for (button, input) in [
            (Button::South, Input::South),
            (Button::East, Input::East),
            (Button::LeftTrigger, Input::LeftShoulder),
            (Button::RightTrigger, Input::RightShoulder),
            (Button::Start, Input::Start),
            (Button::DPadUp, Input::DpadUp),
            (Button::DPadDown, Input::DpadDown),
            (Button::DPadLeft, Input::DpadLeft),
            (Button::DPadRight, Input::DpadRight),
        ] {
            if pad.is_pressed(button) {
                return Some(input);
            }
        }
        // Prefer D-pad/buttons globally, then the left stick. gilrs axes are normalized to [-1, 1].
        let x = pad.value(Axis::LeftStickX);
        let y = pad.value(Axis::LeftStickY);
        if x.abs() >= DEADZONE {
            axes = Some(Input::StickX(x));
        } else if y.abs() >= DEADZONE {
            axes = Some(Input::StickY(y));
        }
    }
    axes
}

/// Start a quiet polling thread. Failure to initialize gilrs (or no attached pad) is harmless.
pub fn start(window: slint::Weak<AppWindow>) {
    thread::Builder::new()
        .name("xmem-controller".into())
        .spawn(move || {
            let Ok(mut gilrs) = GilrsBuilder::new().with_force_feedback(false).build() else {
                return;
            };
            let mut last_action = None;
            let mut repeat_at = Instant::now();
            loop {
                while let Some(event) = gilrs.next_event() {
                    if matches!(event.event, EventType::Connected | EventType::Disconnected) {
                        last_action = None;
                    }
                }
                let action = current_input(&gilrs).and_then(map_input);
                let now = Instant::now();
                if action != last_action {
                    last_action = action;
                    repeat_at = now + INITIAL_REPEAT;
                    if let Some(action) = action {
                        deliver(window.clone(), action);
                    }
                } else if let Some(
                    action @ (Action::Up | Action::Down | Action::Left | Action::Right),
                ) = action
                    && now >= repeat_at
                {
                    deliver(window.clone(), action);
                    repeat_at = now + REPEAT;
                }
                thread::sleep(POLL);
            }
        })
        .ok();
}

fn deliver(window: slint::Weak<AppWindow>, action: Action) {
    let _ = window.upgrade_in_event_loop(move |window| {
        window.global::<Ink>().set_focus_visible(true);
        window.global::<Ink>().set_controller_active(true);
        match action {
            Action::PreviousPage | Action::NextPage => {
                const PAGES: [Page; 4] = [Page::Home, Page::Settings, Page::Profiles, Page::Logs];
                let shell = window.global::<Shell>();
                let current = shell.get_page();
                let index = PAGES.iter().position(|page| *page == current).unwrap_or(0);
                let delta = if action == Action::NextPage {
                    1
                } else {
                    PAGES.len() - 1
                };
                shell.set_page(PAGES[(index + delta) % PAGES.len()]);
            }
            Action::Home => window.global::<Shell>().set_page(Page::Home),
            Action::Select => {
                dispatch_key(&window, Key::Return, false);
            }
            Action::Back => {
                if !dispatch_key(&window, Key::Escape, true) {
                    let shell = window.global::<Shell>();
                    if shell.get_page() != Page::Home {
                        shell.set_page(Page::Home);
                    }
                }
            }
            Action::Up | Action::Left => {
                dispatch_key(&window, Key::Backtab, false);
            }
            Action::Down | Action::Right => {
                dispatch_key(&window, Key::Tab, false);
            }
        }
    });
}

/// Dispatch a complete Slint key press/release pair. Return whether the press was accepted.
fn dispatch_key(window: &AppWindow, key: Key, report: bool) -> bool {
    let text: slint::SharedString = key.into();
    let result = window
        .window()
        .dispatch_event_with_result(WindowEvent::KeyPressed { text: text.clone() });
    window
        .window()
        .dispatch_event(WindowEvent::KeyReleased { text });
    report
        && matches!(
            result,
            Ok(slint::platform::WindowEventDispatchResult::Accepted)
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_buttons_and_directions() {
        for (input, expected) in [
            (Input::South, Action::Select),
            (Input::East, Action::Back),
            (Input::LeftShoulder, Action::PreviousPage),
            (Input::RightShoulder, Action::NextPage),
            (Input::Start, Action::Home),
            (Input::DpadUp, Action::Up),
            (Input::DpadDown, Action::Down),
            (Input::DpadLeft, Action::Left),
            (Input::DpadRight, Action::Right),
            (Input::StickX(-0.8), Action::Left),
            (Input::StickX(0.9), Action::Right),
            (Input::StickY(-1.0), Action::Up),
            (Input::StickY(0.61), Action::Down),
        ] {
            assert_eq!(map_input(input), Some(expected));
        }
    }

    #[test]
    fn stick_deadzone_is_centered_and_repeat_policy_is_directional() {
        assert_eq!(map_input(Input::StickX(0.59)), None);
        assert_eq!(map_input(Input::StickY(-0.6)), None);
        assert_eq!(map_input(Input::StickX(0.6)), None);
        assert_eq!(map_input(Input::StickX(0.61)), Some(Action::Right));
        assert_eq!(INITIAL_REPEAT, Duration::from_millis(400));
        assert_eq!(REPEAT, Duration::from_millis(90));
    }
}
