use std::mem::size_of;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_WHEEL, MOUSEINPUT, MOUSE_EVENT_FLAGS, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE,
    VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_F10, VK_F11, VK_F12, VK_F2, VK_F3, VK_F4, VK_F5, VK_F6,
    VK_F7, VK_F8, VK_F9, VK_HOME, VK_LEFT, VK_LWIN, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN,
    VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos, WHEEL_DELTA};

use crate::input::{AbortMonitor, InputAction, InputController, InputError, MouseButton, ScrollDir};
use crate::storage::MouseSpeed;
use crate::vision::{image_coords_to_screen, MonitorGeometry, UiElement};

pub struct Win32InputController;

impl InputController for Win32InputController {
    fn execute(
        &self,
        action: &InputAction,
        elements: &[UiElement],
        monitor: &MonitorGeometry,
        speed: MouseSpeed,
        abort: &AbortMonitor,
    ) -> Result<(), InputError> {
        ensure_not_aborted(abort)?;

        match action {
            InputAction::ClickElement {
                element_id,
                button,
                double,
            } => {
                let target = resolve_element_target(*element_id, elements, monitor)?;
                move_cursor_smoothly(target, speed, abort)?;
                send_mouse_click(*button, *double, abort)
            }
            InputAction::ClickPoint {
                x_norm,
                y_norm,
                button,
                double,
            } => {
                let target = resolve_point_target(*x_norm, *y_norm, monitor);
                move_cursor_smoothly(target, speed, abort)?;
                send_mouse_click(*button, *double, abort)
            }
            InputAction::TypeText { text, press_enter } => {
                type_unicode_text(text, *press_enter, abort)
            }
            InputAction::PressKeys { keys } => press_key_combo(keys, abort),
            InputAction::Scroll {
                direction,
                amount,
                x_norm,
                y_norm,
            } => {
                if let (Some(x), Some(y)) = (*x_norm, *y_norm) {
                    let target = resolve_point_target(x, y, monitor);
                    move_cursor_smoothly(target, speed, abort)?;
                }
                send_scroll(*direction, *amount, abort)
            }
        }
    }
}

fn ensure_not_aborted(abort: &AbortMonitor) -> Result<(), InputError> {
    if abort.is_aborted() {
        Err(InputError::Aborted)
    } else {
        Ok(())
    }
}

fn speed_params(speed: MouseSpeed) -> (u32, Duration) {
    match speed {
        MouseSpeed::Slow => (30, Duration::from_millis(18)),
        MouseSpeed::Normal => (20, Duration::from_millis(10)),
        MouseSpeed::Fast => (10, Duration::from_millis(4)),
    }
}

pub(crate) fn clamp_to_monitor(x: i32, y: i32, monitor: &MonitorGeometry) -> (i32, i32) {
    let min_x = monitor.origin_x;
    let max_x = monitor
        .origin_x
        .saturating_add(monitor.physical_width.max(1).saturating_sub(1) as i32);
    let min_y = monitor.origin_y;
    let max_y = monitor
        .origin_y
        .saturating_add(monitor.physical_height.max(1).saturating_sub(1) as i32);
    (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
}

pub(crate) fn resolve_point_target(
    x_norm: f32,
    y_norm: f32,
    monitor: &MonitorGeometry,
) -> (i32, i32) {
    let (raw_x, raw_y) = image_coords_to_screen(x_norm, y_norm, monitor);
    clamp_to_monitor(raw_x, raw_y, monitor)
}

pub(crate) fn resolve_element_target(
    element_id: usize,
    elements: &[UiElement],
    monitor: &MonitorGeometry,
) -> Result<(i32, i32), InputError> {
    let el = elements
        .iter()
        .find(|e| e.id == element_id)
        .ok_or(InputError::ElementNotFound(element_id))?;
    let cx = el.bbox.x.saturating_add(el.bbox.width / 2);
    let cy = el.bbox.y.saturating_add(el.bbox.height / 2);
    Ok(clamp_to_monitor(cx, cy, monitor))
}

fn get_cursor_pos() -> Result<(i32, i32), InputError> {
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt) }
        .map_err(|err| InputError::Win32(format!("GetCursorPos failed: {err}")))?;
    Ok((pt.x, pt.y))
}

fn set_cursor_pos(x: i32, y: i32) -> Result<(), InputError> {
    unsafe { SetCursorPos(x, y) }
        .map_err(|err| InputError::Win32(format!("SetCursorPos failed: {err}")))
}

fn move_cursor_smoothly(
    target: (i32, i32),
    speed: MouseSpeed,
    abort: &AbortMonitor,
) -> Result<(), InputError> {
    ensure_not_aborted(abort)?;
    let (steps, delay) = speed_params(speed);
    let start = get_cursor_pos()?;
    if start == target {
        return Ok(());
    }
    let mut expected = start;

    for step in 1..=steps {
        ensure_not_aborted(abort)?;
        let actual = get_cursor_pos()?;
        if abort.check_mouse_deviation(expected, actual) {
            return Err(InputError::Aborted);
        }

        let t = f64::from(step) / f64::from(steps);
        let nx = (f64::from(start.0) + f64::from(target.0 - start.0) * t).round() as i32;
        let ny = (f64::from(start.1) + f64::from(target.1 - start.1) * t).round() as i32;

        set_cursor_pos(nx, ny)?;
        expected = (nx, ny);
        thread::sleep(delay);
    }

    ensure_not_aborted(abort)?;
    let final_actual = get_cursor_pos()?;
    if abort.check_mouse_deviation(expected, final_actual) {
        return Err(InputError::Aborted);
    }

    Ok(())
}

fn send_inputs(inputs: &[INPUT]) -> Result<(), InputError> {
    if inputs.is_empty() {
        return Ok(());
    }
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        return Err(InputError::Win32(format!(
            "SendInput sent {sent} of {} events",
            inputs.len()
        )));
    }
    Ok(())
}

fn mouse_input(flags: MOUSE_EVENT_FLAGS, mouse_data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: mouse_data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send_mouse_click(button: MouseButton, double: bool, abort: &AbortMonitor) -> Result<(), InputError> {
    let (down, up) = match button {
        MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
    };

    ensure_not_aborted(abort)?;
    send_inputs(&[mouse_input(down, 0), mouse_input(up, 0)])?;

    if double {
        thread::sleep(Duration::from_millis(40));
        ensure_not_aborted(abort)?;
        send_inputs(&[mouse_input(down, 0), mouse_input(up, 0)])?;
    }

    Ok(())
}

fn send_scroll(direction: ScrollDir, amount: i32, abort: &AbortMonitor) -> Result<(), InputError> {
    if amount == 0 {
        return Ok(());
    }
    ensure_not_aborted(abort)?;

    let magnitude = amount
        .unsigned_abs()
        .saturating_mul(WHEEL_DELTA)
        .min(i32::MAX as u32) as i32;

    let (flags, delta) = match direction {
        ScrollDir::Up => (MOUSEEVENTF_WHEEL, magnitude),
        ScrollDir::Down => (MOUSEEVENTF_WHEEL, magnitude.saturating_neg()),
        ScrollDir::Right => (MOUSEEVENTF_HWHEEL, magnitude),
        ScrollDir::Left => (MOUSEEVENTF_HWHEEL, magnitude.saturating_neg()),
    };

    send_inputs(&[mouse_input(flags, delta)])
}

pub(crate) fn encode_unicode_char_inputs(ch: char) -> Vec<INPUT> {
    let mut buf = [0u16; 2];
    let units = ch.encode_utf16(&mut buf);
    let mut inputs = Vec::with_capacity(units.len() * 2);
    for &unit in units.iter() {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });
    }
    inputs
}

fn vk_input(vk: VIRTUAL_KEY, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if key_up { KEYEVENTF_KEYUP } else { Default::default() },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn type_unicode_text(text: &str, press_enter: bool, abort: &AbortMonitor) -> Result<(), InputError> {
    for ch in text.chars() {
        ensure_not_aborted(abort)?;
        let inputs = encode_unicode_char_inputs(ch);
        send_inputs(&inputs)?;
    }

    if press_enter {
        ensure_not_aborted(abort)?;
        send_inputs(&[vk_input(VK_RETURN, false), vk_input(VK_RETURN, true)])?;
    }

    Ok(())
}

pub(crate) fn parse_virtual_key(key: &str) -> Result<VIRTUAL_KEY, InputError> {
    if key == " " {
        return Ok(VK_SPACE);
    }

    let normalized = key.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "ctrl" | "control" => Ok(VK_CONTROL),
        "alt" | "menu" => Ok(VK_MENU),
        "shift" => Ok(VK_SHIFT),
        "win" | "super" | "meta" | "lwin" => Ok(VK_LWIN),
        "enter" | "return" => Ok(VK_RETURN),
        "tab" => Ok(VK_TAB),
        "esc" | "escape" => Ok(VK_ESCAPE),
        "backspace" => Ok(VK_BACK),
        "delete" | "del" => Ok(VK_DELETE),
        "up" => Ok(VK_UP),
        "down" => Ok(VK_DOWN),
        "left" => Ok(VK_LEFT),
        "right" => Ok(VK_RIGHT),
        "space" => Ok(VK_SPACE),
        "home" => Ok(VK_HOME),
        "end" => Ok(VK_END),
        "pageup" | "pgup" => Ok(VK_PRIOR),
        "pagedown" | "pgdn" => Ok(VK_NEXT),
        "f1" => Ok(VK_F1),
        "f2" => Ok(VK_F2),
        "f3" => Ok(VK_F3),
        "f4" => Ok(VK_F4),
        "f5" => Ok(VK_F5),
        "f6" => Ok(VK_F6),
        "f7" => Ok(VK_F7),
        "f8" => Ok(VK_F8),
        "f9" => Ok(VK_F9),
        "f10" => Ok(VK_F10),
        "f11" => Ok(VK_F11),
        "f12" => Ok(VK_F12),
        single if single.len() == 1 => {
            let ch = single.as_bytes()[0];
            if ch.is_ascii_lowercase() {
                Ok(VIRTUAL_KEY(u16::from(ch.to_ascii_uppercase())))
            } else if ch.is_ascii_digit() {
                Ok(VIRTUAL_KEY(u16::from(ch)))
            } else {
                Err(InputError::InvalidKey(key.to_string()))
            }
        }
        _ => Err(InputError::InvalidKey(key.to_string())),
    }
}

fn press_key_combo(keys: &[String], abort: &AbortMonitor) -> Result<(), InputError> {
    if keys.is_empty() {
        return Ok(());
    }
    ensure_not_aborted(abort)?;

    let mut vks = Vec::with_capacity(keys.len());
    for key in keys {
        vks.push(parse_virtual_key(key)?);
    }

    let mut inputs = Vec::with_capacity(vks.len() * 2);
    for &vk in &vks {
        inputs.push(vk_input(vk, false));
    }
    for &vk in vks.iter().rev() {
        inputs.push(vk_input(vk, true));
    }

    send_inputs(&inputs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vision::Rect;

    fn secondary_monitor() -> MonitorGeometry {
        MonitorGeometry {
            origin_x: -2880,
            origin_y: -180,
            physical_width: 2880,
            physical_height: 1620,
            dpi_scale: 1.5,
        }
    }

    #[test]
    fn clamps_click_point_corner_inside_monitor_bounds() {
        let monitor = secondary_monitor();
        // image_coords_to_screen(1.0, 1.0) returns (0, 1440); clamped must be (-1, 1439).
        assert_eq!(resolve_point_target(1.0, 1.0, &monitor), (-1, 1439));
        assert_eq!(resolve_point_target(0.0, 0.0, &monitor), (-2880, -180));
        assert_eq!(resolve_point_target(0.5, 0.5, &monitor), (-1440, 630));
    }

    #[test]
    fn resolves_click_element_center_and_rejects_missing_id() {
        let monitor = secondary_monitor();
        let elements = vec![UiElement {
            id: 7,
            name: "Aceptar".into(),
            control_type: "Button".into(),
            bbox: Rect {
                x: -100,
                y: 200,
                width: 120,
                height: 40,
            },
            is_password: false,
            is_enabled: true,
        }];

        // Center x = -100 + 60 = -40 (inside), center y = 200 + 20 = 220 (inside).
        assert_eq!(
            resolve_element_target(7, &elements, &monitor),
            Ok((-40, 220))
        );
        assert_eq!(
            resolve_element_target(99, &elements, &monitor),
            Err(InputError::ElementNotFound(99))
        );
    }

    #[test]
    fn parses_supported_virtual_keys_and_rejects_invalid() {
        assert_eq!(parse_virtual_key("Ctrl"), Ok(VK_CONTROL));
        assert_eq!(parse_virtual_key("alt"), Ok(VK_MENU));
        assert_eq!(parse_virtual_key("Shift"), Ok(VK_SHIFT));
        assert_eq!(parse_virtual_key("win"), Ok(VK_LWIN));
        assert_eq!(parse_virtual_key("enter"), Ok(VK_RETURN));
        assert_eq!(parse_virtual_key("esc"), Ok(VK_ESCAPE));
        assert_eq!(parse_virtual_key("escape"), Ok(VK_ESCAPE));
        assert_eq!(parse_virtual_key("pageup"), Ok(VK_PRIOR));
        assert_eq!(parse_virtual_key("pagedown"), Ok(VK_NEXT));
        assert_eq!(parse_virtual_key("f12"), Ok(VK_F12));
        assert_eq!(parse_virtual_key(" "), Ok(VK_SPACE));
        assert_eq!(parse_virtual_key("c"), Ok(VIRTUAL_KEY(b'C' as u16)));
        assert_eq!(parse_virtual_key("9"), Ok(VIRTUAL_KEY(b'9' as u16)));
        assert_eq!(
            parse_virtual_key("unknown_key"),
            Err(InputError::InvalidKey("unknown_key".to_string()))
        );
    }

    #[test]
    fn encodes_utf16_surrogate_pairs_for_unicode_typing() {
        // BMP accented char -> 1 UTF-16 code unit -> 2 events (down + up).
        let accented = encode_unicode_char_inputs('ñ');
        assert_eq!(accented.len(), 2);
        unsafe {
            assert_eq!(accented[0].Anonymous.ki.wScan, 'ñ' as u16);
            assert_eq!(accented[0].Anonymous.ki.dwFlags, KEYEVENTF_UNICODE);
            assert_eq!(
                accented[1].Anonymous.ki.dwFlags,
                KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
            );
        }

        // Non-BMP emoji -> 2 UTF-16 surrogate code units -> 4 events (down/up per unit).
        let emoji = encode_unicode_char_inputs('🚀');
        assert_eq!(emoji.len(), 4);
        let mut expected = [0u16; 2];
        '🚀'.encode_utf16(&mut expected);
        unsafe {
            assert_eq!(emoji[0].Anonymous.ki.wScan, expected[0]);
            assert_eq!(emoji[2].Anonymous.ki.wScan, expected[1]);
        }
    }

    #[test]
    fn execute_short_circuits_on_abort_missing_element_and_invalid_key() {
        let controller = Win32InputController;
        let monitor = secondary_monitor();
        let abort = AbortMonitor::new();

        abort.trigger();
        let res = controller.execute(
            &InputAction::ClickPoint {
                x_norm: 0.5,
                y_norm: 0.5,
                button: MouseButton::Left,
                double: false,
            },
            &[],
            &monitor,
            MouseSpeed::Fast,
            &abort,
        );
        assert_eq!(res, Err(InputError::Aborted));

        abort.reset();
        let missing = controller.execute(
            &InputAction::ClickElement {
                element_id: 42,
                button: MouseButton::Left,
                double: false,
            },
            &[],
            &monitor,
            MouseSpeed::Fast,
            &abort,
        );
        assert_eq!(missing, Err(InputError::ElementNotFound(42)));

        let invalid = controller.execute(
            &InputAction::PressKeys {
                keys: vec!["ctrl".into(), "not_a_key".into()],
            },
            &[],
            &monitor,
            MouseSpeed::Fast,
            &abort,
        );
        assert_eq!(invalid, Err(InputError::InvalidKey("not_a_key".into())));
    }
}
