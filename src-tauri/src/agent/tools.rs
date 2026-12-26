use serde_json::{json, Value};

use crate::input::{InputAction, MouseButton, ScrollDir};
use crate::provider::{ToolCall, ToolDefinition};
use crate::storage::CompanionMode;

pub fn tools_for_mode(mode: CompanionMode) -> Vec<ToolDefinition> {
    let mut tools = vec![highlight_and_explain_tool()];

    if mode == CompanionMode::Auto {
        tools.extend([
            open_app_tool(),
            open_url_tool(),
            search_youtube_tool(),
            search_web_tool(),
            click_tool(),
            type_text_tool(),
            press_keys_tool(),
            scroll_tool(),
            request_confirmation_tool(),
        ]);
    }

    tools.push(ask_user_tool());
    tools.push(finish_tool());
    tools
}

pub fn parse_input_action(tool_call: &ToolCall) -> Option<InputAction> {
    let args = tool_call.arguments.as_object()?;

    match tool_call.name.as_str() {
        "click" => {
            let button = match args.get("button") {
                None | Some(Value::Null) => MouseButton::Left,
                Some(Value::String(s)) => match s.to_ascii_lowercase().as_str() {
                    "left" => MouseButton::Left,
                    "right" => MouseButton::Right,
                    "middle" => MouseButton::Middle,
                    _ => return None,
                },
                _ => return None,
            };

            let double = match args.get("double") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                _ => return None,
            };

            if let Some(id_val) = args.get("element_id").filter(|v| !v.is_null()) {
                let raw_id = id_val.as_u64()?;
                let element_id = usize::try_from(raw_id).ok()?;
                return Some(InputAction::ClickElement {
                    element_id,
                    button,
                    double,
                });
            }

            let x_norm = parse_finite_f32(args.get("x_norm")?)?;
            let y_norm = parse_finite_f32(args.get("y_norm")?)?;
            Some(InputAction::ClickPoint {
                x_norm,
                y_norm,
                button,
                double,
            })
        }
        "type_text" => {
            let text = args.get("text")?.as_str()?.to_string();
            let press_enter = match args.get("press_enter") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                _ => return None,
            };
            Some(InputAction::TypeText { text, press_enter })
        }
        "press_keys" => {
            let raw_keys = args.get("keys")?.as_array()?;
            if raw_keys.is_empty() {
                return None;
            }
            let mut keys = Vec::with_capacity(raw_keys.len());
            for item in raw_keys {
                let key = item.as_str()?.trim();
                if key.is_empty() {
                    return None;
                }
                keys.push(key.to_string());
            }
            Some(InputAction::PressKeys { keys })
        }
        "scroll" => {
            let direction = match args.get("direction")?.as_str()?.to_ascii_lowercase().as_str() {
                "up" => ScrollDir::Up,
                "down" => ScrollDir::Down,
                "left" => ScrollDir::Left,
                "right" => ScrollDir::Right,
                _ => return None,
            };
            let amount = match args.get("amount") {
                None | Some(Value::Null) => 3,
                Some(v) => {
                    let parsed = i32::try_from(v.as_i64()?).ok()?;
                    if parsed == 0 {
                        return None;
                    }
                    parsed
                }
            };
            let x_norm = match args.get("x_norm") {
                None | Some(Value::Null) => None,
                Some(v) => Some(parse_finite_f32(v)?),
            };
            let y_norm = match args.get("y_norm") {
                None | Some(Value::Null) => None,
                Some(v) => Some(parse_finite_f32(v)?),
            };
            Some(InputAction::Scroll {
                direction,
                amount,
                x_norm,
                y_norm,
            })
        }
        _ => None,
    }
}

fn parse_finite_f32(value: &Value) -> Option<f32> {
    let f = value.as_f64()? as f32;
    if f.is_finite() {
        Some(f)
    } else {
        None
    }
}

fn highlight_and_explain_tool() -> ToolDefinition {
    ToolDefinition {
        name: "highlight_and_explain".into(),
        description: "Highlight a UI element on screen and explain the step in plain language. \
                      Prefer element_id from the numbered list. If no element_id matches, use \
                      bbox_norm with normalized coordinates (0.0 to 1.0) relative to the screenshot."
            .into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "element_id": {
                    "type": "integer",
                    "description": "Preferred: ID from the numbered UI elements list"
                },
                "bbox_norm": {
                    "type": "object",
                    "description": "Fallback rectangle normalized to the screenshot (0.0 = top/left, 1.0 = bottom/right)",
                    "properties": {
                        "x": { "type": "number", "description": "Left edge (0.0 to 1.0)" },
                        "y": { "type": "number", "description": "Top edge (0.0 to 1.0)" },
                        "width": { "type": "number", "description": "Box width (0.0 to 1.0)" },
                        "height": { "type": "number", "description": "Box height (0.0 to 1.0)" }
                    },
                    "required": ["x", "y", "width", "height"]
                },
                "message": {
                    "type": "string",
                    "description": "Short, friendly explanation for the user"
                },
                "speech": {
                    "type": "string",
                    "description": "Optional shorter phrase for text-to-speech"
                }
            },
            "required": ["message"]
        }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllowedAppTarget {
    Executable(&'static str),
    Uri(&'static str),
}

/// Closed allow-list of safe Windows applications/URIs the agent may launch directly.
/// Never passes raw LLM text to a shell.
pub fn resolve_allowed_app(name: &str) -> Option<AllowedAppTarget> {
    let normalized = name
        .trim()
        .to_lowercase()
        .replace('á', "a")
        .replace('é', "e")
        .replace('í', "i")
        .replace('ó', "o")
        .replace('ú', "u");

    match normalized.as_str() {
        "chrome" | "google chrome" => Some(AllowedAppTarget::Executable("chrome.exe")),
        "edge" | "microsoft edge" => Some(AllowedAppTarget::Executable("msedge.exe")),
        "firefox" | "mozilla firefox" => Some(AllowedAppTarget::Executable("firefox.exe")),
        "notepad" | "bloc de notas" => Some(AllowedAppTarget::Executable("notepad.exe")),
        "calc" | "calculator" | "calculadora" => Some(AllowedAppTarget::Executable("calc.exe")),
        "explorer" | "file explorer" | "explorador" | "explorador de archivos" => {
            Some(AllowedAppTarget::Executable("explorer.exe"))
        }
        "settings" | "configuracion" | "ajustes" => {
            Some(AllowedAppTarget::Uri("ms-settings:"))
        }
        "paint" | "mspaint" => Some(AllowedAppTarget::Executable("mspaint.exe")),
        "word" | "microsoft word" => Some(AllowedAppTarget::Executable("winword.exe")),
        "excel" | "microsoft excel" => Some(AllowedAppTarget::Executable("excel.exe")),
        "powerpoint" | "microsoft powerpoint" => {
            Some(AllowedAppTarget::Executable("powerpnt.exe"))
        }
        "outlook" | "microsoft outlook" => Some(AllowedAppTarget::Executable("outlook.exe")),
        "spotify" => Some(AllowedAppTarget::Uri("spotify:")),
        "whatsapp" => Some(AllowedAppTarget::Uri("whatsapp:")),
        "vscode" | "visual studio code" | "vs code" => {
            Some(AllowedAppTarget::Executable("code"))
        }
        _ => None,
    }
}

fn open_app_tool() -> ToolDefinition {
    ToolDefinition {
        name: "open_app".into(),
        description: "Quickly launch a common Windows app by name in one step (chrome, edge, \
                      firefox, notepad, calculator, explorer, settings, paint, word, excel, \
                      powerpoint, outlook, spotify, whatsapp, vscode). Use this instead of \
                      hunting for taskbar or desktop icons. Only set done_message if launching \
                      the app completes the user's ENTIRE request; omit done_message when more \
                      steps are needed (e.g. open Chrome and then search on YouTube)."
            .into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "app": {
                    "type": "string",
                    "description": "App name from the allowed list (e.g. \"chrome\", \"notepad\", \"settings\")"
                },
                "done_message": {
                    "type": "string",
                    "description": "Optional friendly reply ONLY if launching the app completes the ENTIRE request; omit if more steps remain"
                },
                "speech": {
                    "type": "string",
                    "description": "Optional shorter phrase for text-to-speech"
                }
            },
            "required": ["app"]
        }),
    }
}

fn open_url_tool() -> ToolDefinition {
    ToolDefinition {
        name: "open_url".into(),
        description: "Open an http/https URL directly in the default browser in one step."
            .into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "url": {
                    "type": "string",
                    "description": "Full http:// or https:// URL"
                },
                "done_message": {
                    "type": "string",
                    "description": "Optional friendly reply if opening this URL completes the request"
                }
            },
            "required": ["url"]
        }),
    }
}

fn search_youtube_tool() -> ToolDefinition {
    ToolDefinition {
        name: "search_youtube".into(),
        description: "Open YouTube search results for a query directly in one step (much faster and more reliable than clicking Chrome UI)."
            .into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Search query for YouTube"
                }
            },
            "required": ["query"]
        }),
    }
}

fn search_web_tool() -> ToolDefinition {
    ToolDefinition {
        name: "search_web".into(),
        description: "Open Google web search results for a query directly in one step."
            .into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Search query for Google"
                }
            },
            "required": ["query"]
        }),
    }
}

fn click_tool() -> ToolDefinition {
    ToolDefinition {
        name: "click".into(),
        description: "Click a UI element by element_id (preferred) or normalized coordinates. \
                      If this single click finishes the user's request, set done_message to skip \
                      an extra verification round-trip."
            .into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "element_id": {
                    "type": "integer",
                    "description": "ID from the numbered UI elements list"
                },
                "x_norm": {
                    "type": "number",
                    "description": "Normalized X coordinate (0.0 to 1.0)"
                },
                "y_norm": {
                    "type": "number",
                    "description": "Normalized Y coordinate (0.0 to 1.0)"
                },
                "button": {
                    "type": "string",
                    "enum": ["left", "right", "middle"]
                },
                "double": {
                    "type": "boolean"
                },
                "done_message": {
                    "type": "string",
                    "description": "Optional friendly reply if this click completes the entire task"
                }
            }
        }),
    }
}

fn type_text_tool() -> ToolDefinition {
    ToolDefinition {
        name: "type_text".into(),
        description: "Type text into the currently focused field (never for passwords).".into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "text": { "type": "string" },
                "press_enter": { "type": "boolean" }
            },
            "required": ["text"]
        }),
    }
}

fn press_keys_tool() -> ToolDefinition {
    ToolDefinition {
        name: "press_keys".into(),
        description: "Press a keyboard shortcut or sequence of keys (e.g. [\"Ctrl\", \"S\"])."
            .into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "keys": {
                    "type": "array",
                    "items": { "type": "string" },
                    "minItems": 1
                }
            },
            "required": ["keys"]
        }),
    }
}

fn scroll_tool() -> ToolDefinition {
    ToolDefinition {
        name: "scroll".into(),
        description: "Scroll the active view or at optional normalized coordinates.".into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "direction": {
                    "type": "string",
                    "enum": ["up", "down", "left", "right"]
                },
                "amount": {
                    "type": "integer",
                    "description": "Scroll wheel ticks (default 3)"
                },
                "x_norm": { "type": "number" },
                "y_norm": { "type": "number" }
            },
            "required": ["direction"]
        }),
    }
}

fn request_confirmation_tool() -> ToolDefinition {
    ToolDefinition {
        name: "request_confirmation".into(),
        description: "Ask the user for explicit approval before a sensitive or irreversible action."
            .into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "summary": { "type": "string" },
                "reason": { "type": "string" }
            },
            "required": ["summary", "reason"]
        }),
    }
}

fn ask_user_tool() -> ToolDefinition {
    ToolDefinition {
        name: "ask_user".into(),
        description: "Ask the user a clarifying question or ask them to complete a manual step."
            .into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "message": { "type": "string" },
                "speech": { "type": "string" }
            },
            "required": ["message"]
        }),
    }
}

fn finish_tool() -> ToolDefinition {
    ToolDefinition {
        name: "finish".into(),
        description: "Finish the task and summarize the outcome in plain language.".into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "message": { "type": "string" },
                "speech": { "type": "string" }
            },
            "required": ["message"]
        }),
    }
}
