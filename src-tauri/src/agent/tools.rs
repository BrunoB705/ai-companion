use std::collections::HashSet;
use std::path::{Path, PathBuf};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllowedAppTarget {
    Executable(&'static str),
    Uri(&'static str),
    Shortcut(PathBuf),
}

fn normalize_app_query(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_space = true;
    for ch in name.trim().to_lowercase().chars() {
        let mapped = match ch {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            c if c.is_ascii_alphanumeric() => c,
            _ => ' ',
        };
        if mapped == ' ' {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(mapped);
            last_space = false;
        }
    }
    out.trim().to_string()
}

fn is_blocked_shortcut_name(norm_stem: &str) -> bool {
    const BLOCKED: &[&str] = &[
        "uninstall",
        "desinstalar",
        "remove",
        "cmd",
        "command prompt",
        "simbolo del sistema",
        "powershell",
        "regedit",
        "registry editor",
        "editor del registro",
        "diskpart",
        "format",
        "task scheduler",
        "programador de tareas",
    ];
    BLOCKED.iter().any(|b| {
        norm_stem == *b
            || norm_stem.starts_with(&format!("{b} "))
            || norm_stem.ends_with(&format!(" {b}"))
            || norm_stem.contains(&format!(" {b} "))
    })
}

fn collect_shortcuts_in_dir(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_shortcuts_in_dir(&path, depth - 1, out);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if ext.eq_ignore_ascii_case("lnk") || ext.eq_ignore_ascii_case("url") {
                out.push(path);
            }
        }
    }
}

fn shortcut_search_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut seen = HashSet::new();
    let mut push_root = |p: PathBuf| {
        if p.is_dir() && seen.insert(p.clone()) {
            roots.push(p);
        }
    };

    if let Some(appdata) = std::env::var_os("APPDATA") {
        push_root(
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Some(progdata) = std::env::var_os("ProgramData") {
        push_root(
            PathBuf::from(progdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        push_root(PathBuf::from(profile).join("Desktop"));
    }
    if let Some(public_dir) = std::env::var_os("PUBLIC") {
        push_root(PathBuf::from(public_dir).join("Desktop"));
    }
    roots
}

pub fn find_installed_shortcut_in_roots(query: &str, roots: &[PathBuf]) -> Option<PathBuf> {
    let norm_query = match normalize_app_query(query).as_str() {
        "lol" => "league of legends".to_string(),
        "riot" => "riot client".to_string(),
        "obs" => "obs studio".to_string(),
        other => other.to_string(),
    };
    if norm_query.len() < 2 || is_blocked_shortcut_name(&norm_query) {
        return None;
    }

    let query_tokens: Vec<&str> = norm_query.split_whitespace().collect();
    let mut candidates = Vec::new();
    for root in roots {
        collect_shortcuts_in_dir(root, 4, &mut candidates);
    }

    let mut best: Option<(i32, PathBuf)> = None;
    for path in candidates {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let norm_stem = normalize_app_query(stem);
        if norm_stem.is_empty() || is_blocked_shortcut_name(&norm_stem) {
            continue;
        }

        let extra_len = norm_stem.len().saturating_sub(norm_query.len()) as i32;
        let score = if norm_stem == norm_query {
            1000
        } else if norm_stem.starts_with(&norm_query) {
            850 - extra_len
        } else if !query_tokens.is_empty()
            && query_tokens.iter().all(|tok| {
                norm_stem
                    .split_whitespace()
                    .any(|st| st == *tok || st.starts_with(tok))
            })
        {
            700 - extra_len
        } else if norm_query.len() >= 4 && norm_stem.contains(&norm_query) {
            550 - extra_len
        } else {
            continue;
        };

        if best.as_ref().is_none_or(|(best_score, _)| score > *best_score) {
            best = Some((score, path));
        }
    }

    best.map(|(_, path)| path)
}

/// Resuelve aplicaciones comunes de Windows y accesos directos instalados en
/// Menú Inicio / Escritorio (.lnk / .url). Nunca ejecuta comandos arbitrarios.
pub fn resolve_allowed_app(name: &str) -> Option<AllowedAppTarget> {
    let normalized = normalize_app_query(name);

    let builtin = match normalized.as_str() {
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
    };

    if builtin.is_some() {
        return builtin;
    }

    find_installed_shortcut_in_roots(&normalized, &shortcut_search_roots())
        .map(AllowedAppTarget::Shortcut)
}

fn open_app_tool() -> ToolDefinition {
    ToolDefinition {
        name: "open_app".into(),
        description: "Quickly launch ANY installed Windows application or game by name in one step \
                      (checks common Windows apps AND installed Start Menu / Desktop shortcuts, \
                      e.g. chrome, League of Legends, Discord, Steam, Spotify, VS Code, Valorant, etc.). \
                      Always try this first instead of hunting for taskbar or desktop icons. Only set \
                      done_message if launching the app completes the user's ENTIRE request; omit \
                      done_message when more steps are needed."
            .into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "app": {
                    "type": "string",
                    "description": "Name of the installed application or game to launch (e.g. \"chrome\", \"League of Legends\", \"Discord\", \"Steam\")"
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_installed_game_shortcuts_and_blocks_dangerous_ones() {
        let tmp = std::env::temp_dir().join(format!(
            "ai_companion_shortcuts_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("Riot Games")).unwrap();
        let lol = tmp.join("Riot Games").join("League of Legends.lnk");
        let uninstall = tmp.join("Riot Games").join("Uninstall League of Legends.lnk");
        let ps = tmp.join("Windows PowerShell.lnk");
        std::fs::write(&lol, b"").unwrap();
        std::fs::write(&uninstall, b"").unwrap();
        std::fs::write(&ps, b"").unwrap();

        let roots = vec![tmp.clone()];
        assert_eq!(
            find_installed_shortcut_in_roots("League of Legends", &roots),
            Some(lol.clone())
        );
        assert_eq!(
            find_installed_shortcut_in_roots("lol", &roots),
            Some(lol)
        );
        assert_eq!(
            find_installed_shortcut_in_roots("PowerShell", &roots),
            None
        );
        assert_eq!(
            find_installed_shortcut_in_roots("Uninstall League of Legends", &roots),
            None
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
