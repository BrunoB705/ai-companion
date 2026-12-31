use crate::agent::tools::{resolve_allowed_app, AllowedAppTarget};
use crate::storage::Language;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FastAction {
    OpenApp {
        target: AllowedAppTarget,
        display_name: String,
    },
    OpenUrl {
        url: String,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvatarVoiceCommand {
    Show,
    Hide,
    SetAlwaysOnTop(bool),
    SetLocked(bool),
    SetSitMode(bool),
}

/// Detecta comandos vocales directos para controlar el avatar físico en < 1 ms
/// (sin captura de pantalla ni llamada al LLM).
pub fn match_avatar_voice_command(raw_text: &str) -> Option<AvatarVoiceCommand> {
    let norm = normalize(raw_text);
    if norm.is_empty() {
        return None;
    }

    // 1. Dejar de superponerse (always_on_top = false)
    let unpin_phrases = [
        "no te superpongas",
        "deja de superponerte",
        "no te pongas encima",
        "no quedes encima",
        "no estes encima",
        "sali de encima",
        "sal de encima",
        "quita la superposicion",
        "sacar superposicion",
        "saca la superposicion",
        "desactiva siempre encima",
        "no superponer",
        "no superponer el avatar",
        "no superpongas el avatar",
        "don't stay on top",
        "dont stay on top",
        "stop staying on top",
        "unpin avatar",
        "unpin yourself",
        "disable always on top",
    ];
    if unpin_phrases.iter().any(|p| norm.contains(p)) {
        return Some(AvatarVoiceCommand::SetAlwaysOnTop(false));
    }

    // 2. Superponerse (always_on_top = true)
    let pin_phrases = [
        "superponete",
        "superponte",
        "ponete encima",
        "ponte encima",
        "quedate encima",
        "quedate siempre encima",
        "siempre encima",
        "activa siempre encima",
        "superponer el avatar",
        "stay on top",
        "pin avatar",
        "pin yourself",
        "enable always on top",
    ];
    if pin_phrases.iter().any(|p| norm.contains(p)) {
        return Some(AvatarVoiceCommand::SetAlwaysOnTop(true));
    }

    // 3. Ocultar avatar (enabled = false)
    let hide_phrases = [
        "oculta el avatar",
        "ocultar el avatar",
        "ocultar avatar",
        "ocultate",
        "ocultate por favor",
        "escondete",
        "esconde el avatar",
        "desactiva el avatar",
        "quita el avatar",
        "saca el avatar",
        "sali de la pantalla",
        "sal de la pantalla",
        "hide avatar",
        "hide the avatar",
        "hide yourself",
        "disable avatar",
    ];
    if hide_phrases.iter().any(|p| norm.contains(p)) {
        return Some(AvatarVoiceCommand::Hide);
    }

    // 4. Mostrar avatar (enabled = true)
    let show_phrases = [
        "mostra el avatar",
        "muestra el avatar",
        "mostrar el avatar",
        "mostrar avatar",
        "activa el avatar",
        "aparece",
        "volve a pantalla",
        "vuelve a pantalla",
        "volve a la pantalla",
        "show avatar",
        "show the avatar",
        "show yourself",
        "enable avatar",
    ];
    if show_phrases.iter().any(|p| norm.contains(p)) {
        return Some(AvatarVoiceCommand::Show);
    }

    // 5. Desbloquear posición (locked = false) — evaluar antes que "bloquea"
    let unlock_phrases = [
        "desbloquea el avatar",
        "desbloquear el avatar",
        "desbloquear avatar",
        "desbloqueate",
        "unlock avatar",
        "unlock the avatar",
    ];
    if unlock_phrases.iter().any(|p| norm.contains(p)) {
        return Some(AvatarVoiceCommand::SetLocked(false));
    }

    // 6. Bloquear posición / click-through (locked = true)
    let lock_phrases = [
        "bloquea el avatar",
        "bloquear el avatar",
        "bloquear avatar",
        "bloqueate",
        "lock avatar",
        "lock the avatar",
    ];
    if lock_phrases.iter().any(|p| norm.contains(p)) {
        return Some(AvatarVoiceCommand::SetLocked(true));
    }

    // 7. Quedarse sentada (sit_mode = true)
    let sit_phrases = [
        "sentate",
        "sientate",
        "quedate sentada",
        "quedate sentado",
        "stay seated",
        "sit down",
        "take a seat",
    ];
    if sit_phrases.iter().any(|p| norm.contains(p)) {
        return Some(AvatarVoiceCommand::SetSitMode(true));
    }

    // 8. Ponerse de pie (sit_mode = false)
    let stand_phrases = [
        "parate",
        "levantate",
        "ponete de pie",
        "ponte de pie",
        "stand up",
        "get up",
    ];
    if stand_phrases.iter().any(|p| norm.contains(p)) {
        return Some(AvatarVoiceCommand::SetSitMode(false));
    }

    None
}

/// Porcentaje-codifica un texto para query strings de URL (sin dependencias externas).
pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push(hex_upper(b >> 4));
                out.push(hex_upper(b & 0x0F));
            }
        }
    }
    out
}

fn hex_upper(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        10..=15 => (b'A' + (n - 10)) as char,
        _ => '0',
    }
}

pub fn youtube_search_url(query: &str) -> String {
    format!(
        "https://www.youtube.com/results?search_query={}",
        url_encode(query.trim())
    )
}

pub fn google_search_url(query: &str) -> String {
    format!(
        "https://www.google.com/search?q={}",
        url_encode(query.trim())
    )
}

/// Valida que la URL sea estrictamente `http://` o `https://` y sin caracteres de control.
pub fn validate_http_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL vacía".into());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL inválida".into());
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return Err("solo se permiten URLs http:// o https://".into());
    }
    Ok(trimmed.to_string())
}

/// Abre una URL HTTP/HTTPS usando `rundll32 url.dll,FileProtocolHandler` para evitar
/// interpretación de metacaracteres de shell (`&`, `|`, `<`, `>`).
pub fn open_url_safely(raw_url: &str) -> Result<(), String> {
    let url = validate_http_url(raw_url)?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", &url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Ok(())
    }
}

fn normalize(input: &str) -> String {
    input
        .trim()
        .to_lowercase()
        .replace('á', "a")
        .replace('é', "e")
        .replace('í', "i")
        .replace('ó', "o")
        .replace('ú', "u")
        .trim_matches(|c: char| matches!(c, '.' | '!' | '?' | ',' | '¿' | '¡' | '"' | '\''))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Detecta comandos locales determinísticos para ejecutarlos en < 50 ms sin captura ni LLM.
pub fn match_fast_action(raw_text: &str, lang: Language) -> Option<FastAction> {
    let norm = normalize(raw_text);
    if norm.is_empty() {
        return None;
    }

    // 1. Búsqueda en YouTube (ej: "abrí chrome y buscá música en youtube", "busca X en youtube", "search X on youtube")
    if let Some(query) = extract_youtube_query(&norm) {
        let message = match lang {
            Language::Es => format!("Buscando «{query}» en YouTube."),
            Language::En => format!("Searching YouTube for \"{query}\"."),
        };
        return Some(FastAction::OpenUrl {
            url: youtube_search_url(&query),
            message,
        });
    }

    // 2. Búsqueda web en Google (ej: "buscá clima en google", "search rust on google")
    if let Some(query) = extract_google_query(&norm) {
        let message = match lang {
            Language::Es => format!("Buscando «{query}» en Google."),
            Language::En => format!("Searching Google for \"{query}\"."),
        };
        return Some(FastAction::OpenUrl {
            url: google_search_url(&query),
            message,
        });
    }

    // 3. Sitios conocidos directos (ej: "abrí youtube", "open gmail")
    if let Some(site_name) = extract_open_target(&norm) {
        let url = match site_name.as_str() {
            "youtube" => Some("https://www.youtube.com/"),
            "gmail" => Some("https://mail.google.com/"),
            "google" => Some("https://www.google.com/"),
            "whatsapp web" => Some("https://web.whatsapp.com/"),
            "chatgpt" => Some("https://chatgpt.com/"),
            "github" => Some("https://github.com/"),
            _ => None,
        };
        if let Some(u) = url {
            let message = match lang {
                Language::Es => format!("Abriendo {site_name}."),
                Language::En => format!("Opening {site_name}."),
            };
            return Some(FastAction::OpenUrl {
                url: u.to_string(),
                message,
            });
        }

        // 4. Apps de la allow-list (solo si es un pedido simple de abrir la app, sin pasos extra).
        if !site_name.contains(" y ") && !site_name.contains(" and ") {
            if let Some(target) = resolve_allowed_app(&site_name) {
                return Some(FastAction::OpenApp {
                    target,
                    display_name: site_name,
                });
            }
        }
    }

    None
}

fn extract_youtube_query(norm: &str) -> Option<String> {
    if !norm.contains("youtube") {
        return None;
    }
    let after_search = strip_after_any(
        norm,
        &[
            "y busca en youtube ",
            "y buscame en youtube ",
            "and search youtube for ",
            "busca en youtube ",
            "buscame en youtube ",
            "search youtube for ",
            "busca ",
            "buscame ",
            "search for ",
            "search ",
        ],
    )?;

    let cleaned = after_search
        .replace("en youtube", "")
        .replace("on youtube", "")
        .replace("de youtube", "")
        .trim()
        .trim_start_matches("un video de ")
        .trim_start_matches("un video sobre ")
        .trim_start_matches("a video of ")
        .trim_start_matches("a video about ")
        .trim()
        .to_string();

    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn extract_google_query(norm: &str) -> Option<String> {
    if !norm.contains("en google") && !norm.contains("on google") {
        return None;
    }
    let after_search = strip_after_any(
        norm,
        &[
            "busca en google ",
            "buscame en google ",
            "search google for ",
            "busca ",
            "buscame ",
            "search for ",
            "search ",
        ],
    )?;
    let cleaned = after_search
        .replace("en google", "")
        .replace("on google", "")
        .trim()
        .to_string();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn extract_open_target(norm: &str) -> Option<String> {
    let prefixes = [
        "por favor abrime ",
        "por favor abri ",
        "por favor abre ",
        "abrime el ",
        "abrime la ",
        "abrime ",
        "abri el ",
        "abri la ",
        "abri ",
        "abreme el ",
        "abreme la ",
        "abreme ",
        "abre el ",
        "abre la ",
        "abre ",
        "please open ",
        "open the ",
        "open ",
    ];
    for p in prefixes {
        if let Some(rest) = norm.strip_prefix(p) {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn strip_after_any<'a>(haystack: &'a str, markers: &[&str]) -> Option<&'a str> {
    for m in markers {
        if let Some(pos) = haystack.find(m) {
            let after = &haystack[pos + m.len()..];
            if !after.trim().is_empty() {
                return Some(after);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_youtube_and_google_searches_in_spanish_and_english() {
        let yt_es = match_fast_action(
            "Abrime Google Chrome y busca un video de música relajante en YouTube.",
            Language::Es,
        );
        assert!(matches!(
            yt_es,
            Some(FastAction::OpenUrl { url, .. })
                if url == "https://www.youtube.com/results?search_query=musica+relajante"
        ));

        let yt_en = match_fast_action("Open Chrome and search cats on YouTube", Language::En);
        assert!(matches!(
            yt_en,
            Some(FastAction::OpenUrl { url, .. })
                if url == "https://www.youtube.com/results?search_query=cats"
        ));

        let g_es = match_fast_action("Buscá el clima en Google", Language::Es);
        assert!(matches!(
            g_es,
            Some(FastAction::OpenUrl { url, .. })
                if url == "https://www.google.com/search?q=el+clima"
        ));
    }

    #[test]
    fn matches_simple_open_app_and_rejects_multi_step_app_commands() {
        assert!(matches!(
            match_fast_action("Abrime Google Chrome", Language::Es),
            Some(FastAction::OpenApp {
                target: AllowedAppTarget::Executable("chrome.exe"),
                ..
            })
        ));
        assert!(matches!(
            match_fast_action("Abrí YouTube", Language::Es),
            Some(FastAction::OpenUrl { url, .. }) if url == "https://www.youtube.com/"
        ));
        assert!(match_fast_action("Abrime Chrome y mandale un correo a Juan", Language::Es).is_none());
    }

    #[test]
    fn matches_avatar_voice_commands_in_spanish_and_english() {
        assert_eq!(
            match_avatar_voice_command("Por favor no te superpongas que voy a jugar"),
            Some(AvatarVoiceCommand::SetAlwaysOnTop(false))
        );
        assert_eq!(
            match_avatar_voice_command("Superponete de nuevo"),
            Some(AvatarVoiceCommand::SetAlwaysOnTop(true))
        );
        assert_eq!(
            match_avatar_voice_command("Ocultá el avatar"),
            Some(AvatarVoiceCommand::Hide)
        );
        assert_eq!(
            match_avatar_voice_command("Mostrá el avatar"),
            Some(AvatarVoiceCommand::Show)
        );
        assert_eq!(
            match_avatar_voice_command("Desbloqueá el avatar"),
            Some(AvatarVoiceCommand::SetLocked(false))
        );
        assert_eq!(
            match_avatar_voice_command("Bloqueá el avatar"),
            Some(AvatarVoiceCommand::SetLocked(true))
        );
        assert_eq!(
            match_avatar_voice_command("Don't stay on top"),
            Some(AvatarVoiceCommand::SetAlwaysOnTop(false))
        );
        assert_eq!(
            match_avatar_voice_command("Hide avatar please"),
            Some(AvatarVoiceCommand::Hide)
        );
        assert_eq!(
            match_avatar_voice_command("Quédate sentada por favor"),
            Some(AvatarVoiceCommand::SetSitMode(true))
        );
        assert_eq!(
            match_avatar_voice_command("Siéntate"),
            Some(AvatarVoiceCommand::SetSitMode(true))
        );
        assert_eq!(
            match_avatar_voice_command("Sit down"),
            Some(AvatarVoiceCommand::SetSitMode(true))
        );
        assert_eq!(
            match_avatar_voice_command("Levántate"),
            Some(AvatarVoiceCommand::SetSitMode(false))
        );
        assert_eq!(
            match_avatar_voice_command("Stand up"),
            Some(AvatarVoiceCommand::SetSitMode(false))
        );
        assert_eq!(match_avatar_voice_command("¿Qué hora es?"), None);
    }

    #[test]
    fn validate_http_url_allows_only_http_and_https() {
        assert!(validate_http_url("https://www.youtube.com/results?search_query=a+b").is_ok());
        assert!(validate_http_url("http://example.com").is_ok());
        assert!(validate_http_url("file:///C:/Windows/System32/cmd.exe").is_err());
        assert!(validate_http_url("javascript:alert(1)").is_err());
        assert!(validate_http_url("https://example.com\nrm").is_err());
    }
}
