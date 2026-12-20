use std::collections::VecDeque;
use std::mem::size_of;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, HANDLE, HWND, RPC_E_CHANGED_MODE, S_FALSE, S_OK,
};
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
    GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
};

use crate::vision::{
    clip_rect_to_monitor, MonitorGeometry, Rect, UiAutomationReader, UiElement, UiSnapshot,
    VisionError,
};

const MAX_UI_ELEMENTS: usize = 60;
const MAX_VISITED_NODES: usize = 2000;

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

impl UiAutomationReader for WindowsUiaReader {
    fn read_foreground_window(
        &self,
        exclude_pid: u32,
        monitor: &MonitorGeometry,
    ) -> Result<UiSnapshot, VisionError> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() {
            return Ok(UiSnapshot {
                window_title: String::new(),
                is_elevated: false,
                elements: Vec::new(),
            });
        }

        let mut pid: u32 = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == exclude_pid {
            return Ok(UiSnapshot {
                window_title: String::new(),
                is_elevated: false,
                elements: Vec::new(),
            });
        }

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
                });
            }
            Err(e) => return Err(VisionError::Uia(format!("ElementFromHandle failed: {e}"))),
        };

        let walker = unsafe { automation.ControlViewWalker() }
            .map_err(|e| VisionError::Uia(format!("ControlViewWalker failed: {e}")))?;

        let mut elements = Vec::new();
        let mut queue: VecDeque<IUIAutomationElement> = VecDeque::new();
        queue.push_back(root);
        let mut enqueued = 1usize;

        while let Some(node) = queue.pop_front() {
            if elements.len() >= MAX_UI_ELEMENTS {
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

                                if elements.len() >= MAX_UI_ELEMENTS {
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

        Ok(UiSnapshot {
            window_title,
            is_elevated,
            elements,
        })
    }
}
