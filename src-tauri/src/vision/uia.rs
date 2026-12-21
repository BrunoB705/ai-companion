use std::collections::VecDeque;
use std::mem::size_of;
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, HANDLE, HWND, RECT, RPC_E_CHANGED_MODE, S_FALSE, S_OK,
};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{
    OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, UIA_ButtonControlTypeId,
    UIA_CheckBoxControlTypeId, UIA_ComboBoxControlTypeId, UIA_CONTROLTYPE_ID,
    UIA_EditControlTypeId, UIA_HyperlinkControlTypeId, UIA_ListItemControlTypeId,
    UIA_MenuItemControlTypeId, UIA_TabItemControlTypeId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    GWL_EXSTYLE, GW_HWNDNEXT, WS_EX_TOOLWINDOW,
};

use crate::vision::{
    clip_rect_to_monitor, MonitorGeometry, Rect, UiAutomationReader, UiElement, UiSnapshot,
    VisionError,
};

const MAX_FOREGROUND_ELEMENTS: usize = 40;
const MAX_TOTAL_UI_ELEMENTS: usize = 65;
const MAX_VISITED_NODES: usize = 450;
const MAX_WALK_DURATION: Duration = Duration::from_millis(350);
const MAX_ZORDER_WALK: usize = 512;

pub struct WindowsUiaReader;

struct ComGuard {
    should_uninitialize: bool,
}

impl ComGuard {
    fn init_multithreaded() -> Result<Self, VisionError> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == S_OK || hr == S_FALSE {
            Ok(Self {
                should_uninitialize: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                should_uninitialize: false,
            })
        } else {
            Err(VisionError::Uia(format!(
                "CoInitializeEx failed: 0x{:08x}",
                hr.0 as u32
            )))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninitialize {
            unsafe { CoUninitialize() };
        }
    }
}

struct HandleGuard(HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn read_window_title(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if copied <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..copied as usize])
}

fn is_process_elevated(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }

    let access_denied = ERROR_ACCESS_DENIED.to_hresult();

    let process = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(handle) => handle,
        Err(err) => return err.code() == access_denied,
    };
    let _process_guard = HandleGuard(process);

    let mut token = HANDLE::default();
    if let Err(err) = unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } {
        return err.code() == access_denied;
    }
    let _token_guard = HandleGuard(token);

    let mut elevation = TOKEN_ELEVATION::default();
    let mut return_len: u32 = 0;
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut return_len,
        )
    };
    ok.is_ok() && elevation.TokenIsElevated != 0
}

fn interactive_control_type(id: UIA_CONTROLTYPE_ID) -> Option<&'static str> {
    if id == UIA_ButtonControlTypeId {
        Some("Button")
    } else if id == UIA_EditControlTypeId {
        Some("Edit")
    } else if id == UIA_HyperlinkControlTypeId {
        Some("Hyperlink")
    } else if id == UIA_MenuItemControlTypeId {
        Some("MenuItem")
    } else if id == UIA_ListItemControlTypeId {
        Some("ListItem")
    } else if id == UIA_TabItemControlTypeId {
        Some("TabItem")
    } else if id == UIA_CheckBoxControlTypeId {
        Some("CheckBox")
    } else if id == UIA_ComboBoxControlTypeId {
        Some("ComboBox")
    } else {
        None
    }
}

fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
    };
    hr.is_ok() && cloaked != 0
}

#[allow(clippy::too_many_arguments)]
fn is_real_app_window_candidate(
    pid: u32,
    exclude_pid: u32,
    visible: bool,
    minimized: bool,
    ex_style: i32,
    cloaked: bool,
    width: i32,
    height: i32,
) -> bool {
    if pid == 0 || pid == exclude_pid {
        return false;
    }
    if !visible || minimized || cloaked {
        return false;
    }
    if (ex_style as u32) & WS_EX_TOOLWINDOW.0 != 0 {
        return false;
    }
    width > 0 && height > 0
}

fn find_target_window(foreground: HWND, exclude_pid: u32) -> Option<(HWND, u32)> {
    let mut fg_pid: u32 = 0;
    unsafe { GetWindowThreadProcessId(foreground, Some(&mut fg_pid)) };
    if fg_pid != exclude_pid {
        return Some((foreground, fg_pid));
    }

    let mut current = foreground;
    for _ in 0..MAX_ZORDER_WALK {
        let Ok(next) = (unsafe { GetWindow(current, GW_HWNDNEXT) }) else {
            break;
        };
        if next.0.is_null() {
            break;
        }
        current = next;

        let mut pid: u32 = 0;
        unsafe { GetWindowThreadProcessId(current, Some(&mut pid)) };
        if pid == 0 || pid == exclude_pid {
            continue;
        }

        let visible = unsafe { IsWindowVisible(current) }.as_bool();
        if !visible {
            continue;
        }
        let minimized = unsafe { IsIconic(current) }.as_bool();
        if minimized {
            continue;
        }
        let ex_style = unsafe { GetWindowLongW(current, GWL_EXSTYLE) };
        let cloaked = is_window_cloaked(current);
        let mut rect = RECT::default();
        let has_rect = unsafe { GetWindowRect(current, &mut rect) }.is_ok();
        let width = if has_rect {
            rect.right.saturating_sub(rect.left)
        } else {
            0
        };
        let height = if has_rect {
            rect.bottom.saturating_sub(rect.top)
        } else {
            0
        };

        if is_real_app_window_candidate(pid, exclude_pid, visible, minimized, ex_style, cloaked, width, height) {
            return Some((current, pid));
        }
    }

    None
}

pub fn current_target_window_info(exclude_pid: u32) -> Option<(isize, String)> {
    let fg_hwnd = unsafe { GetForegroundWindow() };
    if fg_hwnd.0.is_null() {
        return None;
    }
    let (hwnd, _) = find_target_window(fg_hwnd, exclude_pid)?;
    Some((hwnd.0 as isize, read_window_title(hwnd)))
}

/// Consulta UIA puntual para verificar en tiempo real si el elemento enfocado
/// es un campo de contraseña (usado antes de `TypeText` cuando la observación viene de caché).
pub fn is_focused_element_password(exclude_pid: u32) -> bool {
    let Ok(_com) = ComGuard::init_multithreaded() else {
        return false;
    };
    let Ok(automation) =
        (unsafe { CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER) })
    else {
        return false;
    };
    let Ok(focused) = (unsafe { automation.GetFocusedElement() }) else {
        return false;
    };
    let focused_pid = unsafe { focused.CurrentProcessId() }.unwrap_or(0);
    if focused_pid == exclude_pid as i32 {
        return false;
    }
    unsafe { focused.CurrentIsPassword() }
        .map(|b| b.as_bool())
        .unwrap_or(false)
}

impl UiAutomationReader for WindowsUiaReader {
    fn read_foreground_window(
        &self,
        exclude_pid: u32,
        monitor: &MonitorGeometry,
    ) -> Result<UiSnapshot, VisionError> {
        let fg_hwnd = unsafe { GetForegroundWindow() };
        if fg_hwnd.0.is_null() {
            return Ok(UiSnapshot {
                window_title: String::new(),
                is_elevated: false,
                elements: Vec::new(),
                focused_is_password: false,
            });
        }

        let Some((hwnd, pid)) = find_target_window(fg_hwnd, exclude_pid) else {
            return Ok(UiSnapshot {
                window_title: String::new(),
                is_elevated: false,
                elements: Vec::new(),
                focused_is_password: false,
            });
        };

        let window_title = read_window_title(hwnd);
        let is_elevated = is_process_elevated(pid);

        let _com = ComGuard::init_multithreaded()?;
        let automation: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| VisionError::Uia(format!("CoCreateInstance(CUIAutomation) failed: {e}")))?;

        let root = match unsafe { automation.ElementFromHandle(hwnd) } {
            Ok(el) => el,
            Err(_) if is_elevated => {
                return Ok(UiSnapshot {
                    window_title,
                    is_elevated: true,
                    elements: Vec::new(),
                    focused_is_password: false,
                });
            }
            Err(e) => return Err(VisionError::Uia(format!("ElementFromHandle failed: {e}"))),
        };

        let walker = unsafe { automation.ControlViewWalker() }
            .map_err(|e| VisionError::Uia(format!("ControlViewWalker failed: {e}")))?;

        let mut elements = Vec::new();
        collect_elements_from_hwnd(
            &automation,
            &walker,
            root,
            monitor,
            MAX_FOREGROUND_ELEMENTS,
            &mut elements,
        );

        // Also inspect primary and secondary Windows taskbars visible on the active monitor
        // so pinned apps (e.g. Google Chrome, Edge, Start, Search) get real Set-of-Mark IDs.
        for taskbar_hwnd in find_taskbar_windows() {
            if elements.len() >= MAX_TOTAL_UI_ELEMENTS {
                break;
            }
            if let Ok(tb_root) = unsafe { automation.ElementFromHandle(taskbar_hwnd) } {
                collect_elements_from_hwnd(
                    &automation,
                    &walker,
                    tb_root,
                    monitor,
                    MAX_TOTAL_UI_ELEMENTS,
                    &mut elements,
                );
            }
        }

        let focused_is_password = match unsafe { automation.GetFocusedElement() } {
            Ok(focused) => {
                let focused_pid = unsafe { focused.CurrentProcessId() }.unwrap_or(0);
                if focused_pid == exclude_pid as i32 {
                    false
                } else {
                    unsafe { focused.CurrentIsPassword() }
                        .map(|b| b.as_bool())
                        .unwrap_or(false)
                }
            }
            Err(_) => elements.iter().any(|el| el.is_password),
        };

        Ok(UiSnapshot {
            window_title,
            is_elevated,
            elements,
            focused_is_password,
        })
    }
}

fn find_taskbar_windows() -> Vec<HWND> {
    let mut windows = Vec::new();
    if let Ok(primary) = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) } {
        if !primary.0.is_null() {
            windows.push(primary);
        }
    }
    let mut prev: Option<HWND> = None;
    for _ in 0..8 {
        match unsafe { FindWindowExW(None, prev, w!("Shell_SecondaryTrayWnd"), None) } {
            Ok(hwnd) if !hwnd.0.is_null() => {
                windows.push(hwnd);
                prev = Some(hwnd);
            }
            _ => break,
        }
    }
    windows
}

fn collect_elements_from_hwnd(
    _automation: &IUIAutomation,
    walker: &windows::Win32::UI::Accessibility::IUIAutomationTreeWalker,
    root: IUIAutomationElement,
    monitor: &MonitorGeometry,
    max_total: usize,
    elements: &mut Vec<UiElement>,
) {
    let started = Instant::now();
    let mut queue: VecDeque<IUIAutomationElement> = VecDeque::new();
    queue.push_back(root);
    let mut enqueued = 1usize;

    while let Some(node) = queue.pop_front() {
        if elements.len() >= max_total || started.elapsed() >= MAX_WALK_DURATION {
            break;
        }

        let is_offscreen = unsafe { node.CurrentIsOffscreen() }
            .map(|b| b.as_bool())
            .unwrap_or(false);
        if is_offscreen {
            continue;
        }

        if let Ok(control_type_id) = unsafe { node.CurrentControlType() } {
            if let Some(control_type) = interactive_control_type(control_type_id) {
                let is_enabled = unsafe { node.CurrentIsEnabled() }
                    .map(|b| b.as_bool())
                    .unwrap_or(false);

                if is_enabled {
                    if let Ok(raw_rect) = unsafe { node.CurrentBoundingRectangle() } {
                        let width = raw_rect.right.saturating_sub(raw_rect.left);
                        let height = raw_rect.bottom.saturating_sub(raw_rect.top);
                        let rect = Rect {
                            x: raw_rect.left,
                            y: raw_rect.top,
                            width,
                            height,
                        };

                        if let Some(bbox) = clip_rect_to_monitor(&rect, monitor) {
                            let name = unsafe { node.CurrentName() }
                                .map(|s| s.to_string())
                                .unwrap_or_default();
                            // Reads UIA_IsPasswordPropertyId via its typed COM accessor.
                            let is_password = unsafe { node.CurrentIsPassword() }
                                .map(|b| b.as_bool())
                                .unwrap_or(false);

                            elements.push(UiElement {
                                id: elements.len() + 1,
                                name,
                                control_type: control_type.to_string(),
                                bbox,
                                is_password,
                                is_enabled: true,
                            });

                            if elements.len() >= max_total {
                                break;
                            }
                        }
                    }
                }
            }
        }

        if enqueued >= MAX_VISITED_NODES {
            continue;
        }

        if let Ok(mut child) = unsafe { walker.GetFirstChildElement(&node) } {
            loop {
                let next = unsafe { walker.GetNextSiblingElement(&child) }.ok();
                queue.push_back(child);
                enqueued += 1;
                if enqueued >= MAX_VISITED_NODES {
                    break;
                }
                match next {
                    Some(n) => child = n,
                    None => break,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_app_window_candidate_filters_overlays_and_excluded_pids() {
        let tool = WS_EX_TOOLWINDOW.0 as i32;
        assert!(is_real_app_window_candidate(100, 42, true, false, 0, false, 800, 600));
        assert!(!is_real_app_window_candidate(42, 42, true, false, 0, false, 800, 600));
        assert!(!is_real_app_window_candidate(0, 42, true, false, 0, false, 800, 600));
        assert!(!is_real_app_window_candidate(100, 42, false, false, 0, false, 800, 600));
        assert!(!is_real_app_window_candidate(100, 42, true, true, 0, false, 800, 600));
        assert!(!is_real_app_window_candidate(100, 42, true, false, tool, false, 800, 600));
        assert!(!is_real_app_window_candidate(100, 42, true, false, 0, true, 800, 600));
        assert!(!is_real_app_window_candidate(100, 42, true, false, 0, false, 0, 600));
        assert!(!is_real_app_window_candidate(100, 42, true, false, 0, false, 800, 0));
    }
}
