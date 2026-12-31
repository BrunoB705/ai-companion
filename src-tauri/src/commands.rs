use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, PhysicalSize, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};
use tokio_util::sync::CancellationToken;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
use xcap::Monitor;

use crate::agent::fast_path::{match_avatar_voice_command, AvatarVoiceCommand};
use crate::agent::{AgentEvent, AgentOrchestrator, AgentState, TurnOptions};
use crate::avatar::{clamp_avatar_size, AvatarAssetSlot, AvatarAssetStore, AvatarError};
use crate::input::AbortMonitor;
use crate::provider::opencode_go::OpenCodeGoProvider;
use crate::provider::{
    pick_default_model, LlmProvider, ProviderError, TurnRequest, TurnResponse, UsageSnapshot,
    VisionModelInfo,
};
use crate::storage::{AppSettings, AvatarSettings, Language, SecretStore, SettingsStore};
use crate::vision::{MonitorGeometry, Rect};
use crate::voice::{
    compute_summary, read_jsonl, AudioRecorder, DeepgramStt, HandsFreeCallbacks, HandsFreeConfig,
    HandsFreeController, HandsFreeEvent, LatencySummary, SttEngine, TtsEngine,
    TurnLatencyTracker, VoiceError, VoiceModelManager, VoicePackStatus, OWW_EMBEDDING_SPEC,
    OWW_HEY_JARVIS_SPEC, OWW_MELSPEC_SPEC, PIPER_EN_US_CONFIG, PIPER_EN_US_MODEL,
    PIPER_ES_ES_CONFIG, PIPER_ES_ES_MODEL, WHISPER_BASE_SPEC,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidateKeyResult {
    pub models: Vec<VisionModelInfo>,
    pub selected_model: String,
    pub usage: UsageSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayHighlightPayload {
    pub bbox: Rect,
    pub message: String,
    pub step_done_button: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceDownloadProgressPayload {
    pub asset_id: String,
    pub downloaded: u64,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssistantMessagePayload {
    text: String,
    speech: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceDiagnostics {
    pub hands_free_active: bool,
    pub whisper_backend: String,
    pub whisper_model: Option<String>,
    pub vad_ready: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WakeWordStatus {
    pub ready: bool,
    pub active_model: Option<String>,
    pub custom_model_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfirmationRequestedPayload {
    id: String,
    summary: String,
    reason: String,
}

pub struct UnconfiguredProvider;

#[async_trait]
impl LlmProvider for UnconfiguredProvider {
    async fn list_vision_models(&self) -> Result<Vec<VisionModelInfo>, ProviderError> {
        Err(ProviderError::InvalidApiKey)
    }

    async fn get_usage(&self) -> Result<UsageSnapshot, ProviderError> {
        Err(ProviderError::InvalidApiKey)
    }

    async fn complete_turn(&self, _req: TurnRequest) -> Result<TurnResponse, ProviderError> {
        Err(ProviderError::InvalidApiKey)
    }
}

pub const DEFAULT_HOTKEY: &str = "Ctrl+Shift+Space";

pub fn parse_hotkey_str(raw: &str, lang: Language) -> Result<Shortcut, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(invalid_hotkey_message(lang));
    }
    Shortcut::from_str(trimmed).map_err(|_| invalid_hotkey_message(lang))
}

pub struct AppState {
    pub settings_store: SettingsStore,
    pub settings: Mutex<AppSettings>,
    pub registered_hotkey: Mutex<Option<Shortcut>>,
    pub secret_store: Arc<dyn SecretStore>,
    pub provider: Arc<RwLock<Option<Arc<dyn LlmProvider>>>>,
    pub orchestrator: Arc<AgentOrchestrator>,
    pub abort_monitor: Arc<AbortMonitor>,
    pub recorder: Arc<AudioRecorder>,
    pub hands_free: Arc<HandsFreeController>,
    pub voice_models: Arc<VoiceModelManager>,
    pub deepgram_stt: Arc<DeepgramStt>,
    pub stt: Arc<dyn SttEngine>,
    pub tts: Arc<dyn TtsEngine>,
    pub tts_cancel: Arc<Mutex<CancellationToken>>,
    pub turn_cancel: Arc<Mutex<CancellationToken>>,
    pub current_agent_state: Arc<Mutex<AgentState>>,
    pub last_voice_timing: Arc<Mutex<Option<(Instant, u64)>>>,
    pub control_border_active: Arc<AtomicBool>,
    pub highlight_active: Arc<AtomicBool>,
    pub turn_running: Arc<AtomicBool>,
    pub avatar_store: Arc<AvatarAssetStore>,
}

struct TurnRunningGuard(Arc<AtomicBool>);

impl TurnRunningGuard {
    fn try_acquire(flag: &Arc<AtomicBool>) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| Self(Arc::clone(flag)))
    }
}

impl Drop for TurnRunningGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

pub fn advance_guide_step_prompt(lang: Language) -> &'static str {
    match lang {
        Language::Es => "Ya hice ese paso. Mira la pantalla de nuevo y dime el siguiente paso.",
        Language::En => {
            "I completed that step. Look at the screen again and guide me to the next step."
        }
    }
}

pub fn format_storage_error(lang: Language) -> String {
    match lang {
        Language::Es => {
            "No pudimos guardar tu configuración de forma segura. Inténtalo de nuevo.".into()
        }
        Language::En => "We couldn't save your settings securely. Please try again.".into(),
    }
}

pub fn format_voice_error(err: &VoiceError, lang: Language) -> String {
    match (err, lang) {
        (VoiceError::SidecarMissing(_), Language::Es) => {
            "El componente de voz todavía no está disponible en este equipo.".into()
        }
        (VoiceError::SidecarMissing(_), Language::En) => {
            "The voice component is not available on this computer yet.".into()
        }
        (VoiceError::ChecksumMismatch { .. }, Language::Es) => {
            "El archivo de voz descargado no superó la comprobación de seguridad. Intenta descargarlo de nuevo."
                .into()
        }
        (VoiceError::ChecksumMismatch { .. }, Language::En) => {
            "The downloaded voice file didn't pass the safety check. Please try downloading it again."
                .into()
        }
        (VoiceError::Download(_), Language::Es) => {
            "No pudimos descargar el paquete de voz. Revisa tu conexión a internet e inténtalo de nuevo."
                .into()
        }
        (VoiceError::Download(_), Language::En) => {
            "We couldn't download the voice pack. Please check your internet connection and try again."
                .into()
        }
        (VoiceError::Audio(_), Language::Es) => {
            "No pudimos acceder al micrófono o al audio. Comprueba que tu micrófono esté conectado y disponible."
                .into()
        }
        (VoiceError::Audio(_), Language::En) => {
            "We couldn't access your microphone or audio. Make sure your microphone is connected and available."
                .into()
        }
        (VoiceError::Io(_), Language::Es) => {
            "No pudimos leer o guardar los archivos de voz en este equipo. Inténtalo de nuevo."
                .into()
        }
        (VoiceError::Io(_), Language::En) => {
            "We couldn't read or save the voice files on this computer. Please try again.".into()
        }
        (VoiceError::Process(_), Language::Es) => {
            "Ocurrió un problema al procesar el audio. Inténtalo de nuevo.".into()
        }
        (VoiceError::Process(_), Language::En) => {
            "Something went wrong while processing audio. Please try again.".into()
        }
    }
}

pub fn physical_bbox_to_logical(bbox: Rect, monitor: &MonitorGeometry) -> Rect {
    let scale = if monitor.dpi_scale.is_finite() && monitor.dpi_scale > 0.0 {
        monitor.dpi_scale
    } else {
        1.0
    };

    let rel_x = (i64::from(bbox.x) - i64::from(monitor.origin_x)) as f32;
    let rel_y = (i64::from(bbox.y) - i64::from(monitor.origin_y)) as f32;

    Rect {
        x: (rel_x / scale).round() as i32,
        y: (rel_y / scale).round() as i32,
        width: (bbox.width.max(0) as f32 / scale).round() as i32,
        height: (bbox.height.max(0) as f32 / scale).round() as i32,
    }
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> AppSettings {
    lock_unpoisoned(&state.settings).clone()
}

#[tauri::command]
pub fn save_settings(
    mut settings: AppSettings,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let lang = settings.language;
    settings.hotkey = settings.hotkey.trim().to_string();

    let (current_hotkey, old_shortcut) = {
        let cur = lock_unpoisoned(&state.settings);
        let reg = *lock_unpoisoned(&state.registered_hotkey);
        (cur.hotkey.clone(), reg)
    };

    let mut swapped_shortcut: Option<(Option<Shortcut>, Shortcut)> = None;
    if settings.hotkey != current_hotkey {
        let new_shortcut = parse_hotkey_str(&settings.hotkey, lang)?;
        if Some(new_shortcut) != old_shortcut {
            let manager = app.global_shortcut();
            if let Some(old) = old_shortcut {
                let _ = manager.unregister(old);
            }
            if manager.register(new_shortcut).is_err() {
                if let Some(old) = old_shortcut {
                    let _ = manager.register(old);
                }
                return Err(hotkey_registration_error_message(lang));
            }
            swapped_shortcut = Some((old_shortcut, new_shortcut));
        }
    }

    if state.settings_store.save(&settings).is_err() {
        if let Some((prev_opt, new_shortcut)) = swapped_shortcut {
            let manager = app.global_shortcut();
            let _ = manager.unregister(new_shortcut);
            if let Some(prev) = prev_opt {
                let _ = manager.register(prev);
            }
        }
        return Err(format_storage_error(lang));
    }

    if let Some((_, new_shortcut)) = swapped_shortcut {
        *lock_unpoisoned(&state.registered_hotkey) = Some(new_shortcut);
    }
    if let Some(provider) = read_unpoisoned(&state.provider).as_ref() {
        provider.set_reasoning_mode(settings.reasoning_mode);
    }
    let prev_voice_cfg = {
        let cur = lock_unpoisoned(&state.settings);
        (
            cur.wake_word_enabled,
            cur.wake_word_window_secs,
            cur.vad_silence_ms,
            cur.barge_in_enabled,
            cur.echo_guard_mode,
        )
    };
    let next_voice_cfg = (
        settings.wake_word_enabled,
        settings.wake_word_window_secs,
        settings.vad_silence_ms,
        settings.barge_in_enabled,
        settings.echo_guard_mode,
    );

    settings.avatar.size_px = clamp_avatar_size(settings.avatar.size_px);
    let avatar_cfg = settings.avatar.clone();
    *lock_unpoisoned(&state.settings) = settings;
    sync_avatar_window(&app, &avatar_cfg);

    if prev_voice_cfg != next_voice_cfg && state.hands_free.is_active() {
        let _ = set_hands_free_active(false, app.clone(), state.clone());
        let _ = set_hands_free_active(true, app, state);
    }
    Ok(())
}

pub fn sync_avatar_window(app: &AppHandle, cfg: &AvatarSettings) {
    let Some(win) = app.get_webview_window("avatar") else {
        return;
    };

    let size = clamp_avatar_size(cfg.size_px);
    let aspect = match cfg.mode {
        crate::storage::AvatarMode::Vrm => 1.62,
        _ => 1.18,
    };
    let height = ((size as f64) * aspect).round() as u32;
    let _ = win.set_size(LogicalSize::new(f64::from(size), f64::from(height)));
    let _ = win.set_always_on_top(cfg.always_on_top);
    let _ = win.set_ignore_cursor_events(cfg.locked);

    if let (Some(x), Some(y)) = (cfg.position_x, cfg.position_y) {
        let _ = win.set_position(PhysicalPosition::new(x, y));
    } else if let Ok(Some(monitor)) = win.primary_monitor() {
        let mon_pos = monitor.position();
        let mon_size = monitor.size();
        let scale = monitor.scale_factor();
        let phys_w = (f64::from(size) * scale).round() as i32;
        let phys_h = (f64::from(height) * scale).round() as i32;
        let margin = (24.0 * scale).round() as i32;
        let taskbar_margin = (64.0 * scale).round() as i32;
        let x = mon_pos.x + (mon_size.width as i32 - phys_w - margin).max(0);
        let y = mon_pos.y + (mon_size.height as i32 - phys_h - taskbar_margin).max(0);
        let _ = win.set_position(PhysicalPosition::new(x, y));
    }

    if cfg.enabled {
        let _ = win.show();
    } else {
        let _ = win.hide();
    }

    let _ = app.emit_to("avatar", "avatar:settings_updated", cfg);
}

fn format_avatar_error(err: &AvatarError, lang: Language) -> String {
    match (err, lang) {
        (AvatarError::FileTooLarge, Language::Es) => {
            "El archivo es demasiado grande (máximo 5 MB para imágenes y 30 MB para VRM).".into()
        }
        (AvatarError::FileTooLarge, Language::En) => {
            "The file is too large (max 5 MB for images and 30 MB for VRM).".into()
        }
        (AvatarError::UnsupportedFormat, Language::Es) => {
            "Formato no compatible. Usa JPG, PNG, WebP o un archivo .vrm válido.".into()
        }
        (AvatarError::UnsupportedFormat, Language::En) => {
            "Unsupported format. Please use JPG, PNG, WebP, or a valid .vrm file.".into()
        }
        (_, Language::Es) => "No se pudo procesar el archivo del avatar.".into(),
        (_, Language::En) => "Could not process the avatar file.".into(),
    }
}

#[tauri::command]
pub fn save_avatar_asset(
    slot: String,
    bytes: Vec<u8>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let lang = lock_unpoisoned(&state.settings).language;
    let parsed_slot =
        AvatarAssetSlot::parse(&slot).map_err(|e| format_avatar_error(&e, lang))?;
    let file_name = state
        .avatar_store
        .save_asset(parsed_slot, &bytes)
        .map_err(|e| format_avatar_error(&e, lang))?;

    let mut updated = lock_unpoisoned(&state.settings).clone();
    match parsed_slot {
        AvatarAssetSlot::Idle => updated.avatar.image_slots.idle = Some(file_name.clone()),
        AvatarAssetSlot::Talking => updated.avatar.image_slots.talking = Some(file_name.clone()),
        AvatarAssetSlot::Blink => updated.avatar.image_slots.blink = Some(file_name.clone()),
        AvatarAssetSlot::Thinking => {
            updated.avatar.image_slots.thinking = Some(file_name.clone())
        }
        AvatarAssetSlot::Vrm => updated.avatar.vrm_file = Some(file_name.clone()),
    }

    state
        .settings_store
        .save(&updated)
        .map_err(|_| format_storage_error(lang))?;
    let avatar_cfg = updated.avatar.clone();
    *lock_unpoisoned(&state.settings) = updated;
    sync_avatar_window(&app, &avatar_cfg);
    Ok(file_name)
}

#[tauri::command]
pub fn load_avatar_asset(
    file_name: String,
    state: State<'_, AppState>,
) -> Result<tauri::ipc::Response, String> {
    let lang = lock_unpoisoned(&state.settings).language;
    let bytes = state
        .avatar_store
        .read_asset(&file_name)
        .map_err(|e| format_avatar_error(&e, lang))?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub fn delete_avatar_asset(
    slot: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let lang = lock_unpoisoned(&state.settings).language;
    let parsed_slot =
        AvatarAssetSlot::parse(&slot).map_err(|e| format_avatar_error(&e, lang))?;
    state.avatar_store.delete_slot(parsed_slot);

    let mut updated = lock_unpoisoned(&state.settings).clone();
    match parsed_slot {
        AvatarAssetSlot::Idle => updated.avatar.image_slots.idle = None,
        AvatarAssetSlot::Talking => updated.avatar.image_slots.talking = None,
        AvatarAssetSlot::Blink => updated.avatar.image_slots.blink = None,
        AvatarAssetSlot::Thinking => updated.avatar.image_slots.thinking = None,
        AvatarAssetSlot::Vrm => updated.avatar.vrm_file = None,
    }

    state
        .settings_store
        .save(&updated)
        .map_err(|_| format_storage_error(lang))?;
    let avatar_cfg = updated.avatar.clone();
    *lock_unpoisoned(&state.settings) = updated;
    sync_avatar_window(&app, &avatar_cfg);
    Ok(())
}

#[tauri::command]
pub fn set_avatar_position(
    x: i32,
    y: i32,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut updated = lock_unpoisoned(&state.settings).clone();
    let lang = updated.language;
    updated.avatar.position_x = Some(x);
    updated.avatar.position_y = Some(y);
    state
        .settings_store
        .save(&updated)
        .map_err(|_| format_storage_error(lang))?;
    *lock_unpoisoned(&state.settings) = updated;
    Ok(())
}

#[tauri::command]
pub fn set_avatar_locked(
    locked: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut updated = lock_unpoisoned(&state.settings).clone();
    let lang = updated.language;
    updated.avatar.locked = locked;
    state
        .settings_store
        .save(&updated)
        .map_err(|_| format_storage_error(lang))?;
    let avatar_cfg = updated.avatar.clone();
    *lock_unpoisoned(&state.settings) = updated;
    sync_avatar_window(&app, &avatar_cfg);
    Ok(())
}

#[tauri::command]
pub fn set_avatar_always_on_top(
    always_on_top: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut updated = lock_unpoisoned(&state.settings).clone();
    let lang = updated.language;
    updated.avatar.always_on_top = always_on_top;
    state
        .settings_store
        .save(&updated)
        .map_err(|_| format_storage_error(lang))?;
    let avatar_cfg = updated.avatar.clone();
    *lock_unpoisoned(&state.settings) = updated;
    sync_avatar_window(&app, &avatar_cfg);
    Ok(())
}

#[tauri::command]
pub fn set_avatar_size(
    size_px: u32,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<u32, String> {
    let mut updated = lock_unpoisoned(&state.settings).clone();
    let lang = updated.language;
    let clamped = clamp_avatar_size(size_px);
    updated.avatar.size_px = clamped;
    state
        .settings_store
        .save(&updated)
        .map_err(|_| format_storage_error(lang))?;
    let avatar_cfg = updated.avatar.clone();
    *lock_unpoisoned(&state.settings) = updated;
    sync_avatar_window(&app, &avatar_cfg);
    Ok(clamped)
}

#[tauri::command]
pub fn set_avatar_sit_mode(
    sit: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut updated = lock_unpoisoned(&state.settings).clone();
    let lang = updated.language;
    updated.avatar.vrm_sit_mode = sit;
    state
        .settings_store
        .save(&updated)
        .map_err(|_| format_storage_error(lang))?;
    let avatar_cfg = updated.avatar.clone();
    *lock_unpoisoned(&state.settings) = updated;
    sync_avatar_window(&app, &avatar_cfg);
    Ok(())
}

fn normalize_rotation_deg(deg: f32) -> f32 {
    if !deg.is_finite() {
        return 0.0;
    }
    let mut wrapped = (deg + 180.0).rem_euclid(360.0) - 180.0;
    if wrapped <= -180.0 {
        wrapped = 180.0;
    }
    (wrapped * 10.0).round() / 10.0
}

#[tauri::command]
pub fn set_avatar_rotation(
    rotation_deg: f32,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<f32, String> {
    let mut updated = lock_unpoisoned(&state.settings).clone();
    let lang = updated.language;
    let normalized = normalize_rotation_deg(rotation_deg);
    updated.avatar.vrm_rotation_deg = normalized;
    state
        .settings_store
        .save(&updated)
        .map_err(|_| format_storage_error(lang))?;
    let avatar_cfg = updated.avatar.clone();
    *lock_unpoisoned(&state.settings) = updated;
    sync_avatar_window(&app, &avatar_cfg);
    Ok(normalized)
}

#[tauri::command]
pub fn toggle_avatar_visible(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<bool, String> {
    let mut updated = lock_unpoisoned(&state.settings).clone();
    let lang = updated.language;
    updated.avatar.enabled = !updated.avatar.enabled;
    let enabled = updated.avatar.enabled;
    state
        .settings_store
        .save(&updated)
        .map_err(|_| format_storage_error(lang))?;
    let avatar_cfg = updated.avatar.clone();
    *lock_unpoisoned(&state.settings) = updated;
    sync_avatar_window(&app, &avatar_cfg);
    Ok(enabled)
}

#[tauri::command]
pub fn toggle_dock_from_avatar(app: AppHandle) -> Result<(), String> {
    if let Some(dock) = app.get_webview_window("dock") {
        let visible = dock.is_visible().unwrap_or(false);
        let focused = dock.is_focused().unwrap_or(false);
        if visible && focused {
            let _ = dock.hide();
        } else {
            let _ = dock.show();
            let _ = dock.unminimize();
            let _ = dock.set_focus();
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn validate_and_save_api_key(
    api_key: String,
    state: State<'_, AppState>,
) -> Result<ValidateKeyResult, String> {
    let lang = lock_unpoisoned(&state.settings).language;
    let trimmed = api_key.trim().to_string();
    if trimmed.is_empty() {
        return Err(empty_api_key_message(lang));
    }

    let current_reasoning_mode = lock_unpoisoned(&state.settings).reasoning_mode;
    let candidate = Arc::new(OpenCodeGoProvider::new(trimmed.clone()));
    candidate.set_reasoning_mode(current_reasoning_mode);
    let usage = candidate
        .get_usage()
        .await
        .map_err(|err| err.user_message(lang))?;
    let models = candidate
        .list_vision_models()
        .await
        .map_err(|err| err.user_message(lang))?;

    let selected_model =
        pick_default_model(&models).ok_or_else(|| no_vision_models_message(lang))?;

    state
        .secret_store
        .set_api_key(&trimmed)
        .map_err(|_| format_storage_error(lang))?;

    let mut updated = lock_unpoisoned(&state.settings).clone();
    updated.model_id = Some(selected_model.clone());
    state
        .settings_store
        .save(&updated)
        .map_err(|_| format_storage_error(lang))?;

    *lock_unpoisoned(&state.settings) = updated;
    let provider_dyn: Arc<dyn LlmProvider> = candidate;
    *write_unpoisoned(&state.provider) = Some(Arc::clone(&provider_dyn));
    state.orchestrator.set_provider(provider_dyn);

    Ok(ValidateKeyResult {
        models,
        selected_model,
        usage,
    })
}

#[tauri::command]
pub async fn list_models(state: State<'_, AppState>) -> Result<Vec<VisionModelInfo>, String> {
    let lang = lock_unpoisoned(&state.settings).language;
    let provider = require_provider(&state.provider, lang)?;
    provider
        .list_vision_models()
        .await
        .map_err(|err| err.user_message(lang))
}

#[tauri::command]
pub async fn get_usage(state: State<'_, AppState>) -> Result<UsageSnapshot, String> {
    let lang = lock_unpoisoned(&state.settings).language;
    let provider = require_provider(&state.provider, lang)?;
    provider
        .get_usage()
        .await
        .map_err(|err| err.user_message(lang))
}

#[tauri::command]
pub fn start_voice_input(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let lang = lock_unpoisoned(&state.settings).language;
    if state.hands_free.is_active() {
        state.hands_free.stop();
        let _ = app.emit("voice:hands_free_state", false);
    }
    cancel_tts(&state.tts_cancel);
    state
        .recorder
        .start()
        .map_err(|err| format_voice_error(&err, lang))
}

#[tauri::command]
pub async fn stop_voice_input(state: State<'_, AppState>) -> Result<String, String> {
    let lang = lock_unpoisoned(&state.settings).language;
    let recorder = Arc::clone(&state.recorder);
    let wav_bytes = tokio::task::spawn_blocking(move || recorder.stop_to_wav_16k())
        .await
        .map_err(|_| format_voice_error(&VoiceError::Audio("join failed".into()), lang))?
        .map_err(|err| format_voice_error(&err, lang))?;

    let t_eot = Instant::now();
    let stt_start = Instant::now();
    let transcript = state
        .stt
        .transcribe(wav_bytes, lang)
        .await
        .map_err(|err| format_voice_error(&err, lang))?;
    let stt_ms = stt_start.elapsed().as_millis() as u64;
    *lock_unpoisoned(&state.last_voice_timing) = Some((t_eot, stt_ms));
    Ok(transcript)
}

#[tauri::command]
pub fn send_text_message(
    text: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    spawn_agent_turn(text, &app, &state)
}

#[tauri::command]
pub fn advance_guide_step(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let lang = lock_unpoisoned(&state.settings).language;
    spawn_agent_turn(advance_guide_step_prompt(lang).to_string(), &app, &state)
}

#[tauri::command]
pub fn respond_confirmation(approved: bool, state: State<'_, AppState>) -> Result<(), String> {
    state.orchestrator.resolve_confirmation(approved);
    Ok(())
}

struct ActiveDeepgramWs {
    pcm_tx: tokio::sync::mpsc::UnboundedSender<Vec<i16>>,
    result_handle: tauri::async_runtime::JoinHandle<Result<String, VoiceError>>,
}

#[tauri::command]
pub fn set_hands_free_active(
    active: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<bool, String> {
    if !active {
        state.hands_free.stop();
        let _ = app.emit("voice:hands_free_state", false);
        let _ = app.emit("voice:wake_word", false);
        return Ok(false);
    }

    let settings = lock_unpoisoned(&state.settings).clone();
    let lang = settings.language;
    let wake_ready = state.voice_models.wakeword_ready();
    let wake_enabled = settings.wake_word_enabled && wake_ready;
    eprintln!(
        "[voice] manos libres iniciado (wake_word_setting={}, wake_ready={}, active_wake_word={})",
        settings.wake_word_enabled, wake_ready, wake_enabled
    );
    let config = HandsFreeConfig {
        silence_end_ms: settings.vad_silence_ms.clamp(250, 2000),
        barge_in_enabled: settings.barge_in_enabled,
        echo_guard_mode: settings.echo_guard_mode,
        wake_word_enabled: wake_enabled,
        wake_window_secs: u64::from(settings.wake_word_window_secs.clamp(5, 120)),
        wakeword_dir: Some(state.voice_models.wakeword_dir()),
    };

    let tts_for_speaking = Arc::clone(&state.tts);
    let current_state_for_speaking = Arc::clone(&state.current_agent_state);
    let is_assistant_speaking: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
        if tts_for_speaking.is_speaking() {
            return true;
        }
        matches!(
            *lock_unpoisoned(&current_state_for_speaking),
            AgentState::Speaking | AgentState::Thinking | AgentState::Capturing
        )
    });

    let current_state_for_block = Arc::clone(&state.current_agent_state);
    let is_barge_in_blocked: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
        matches!(
            *lock_unpoisoned(&current_state_for_block),
            AgentState::AwaitingConfirmation | AgentState::Acting | AgentState::Verifying
        )
    });

    let app_for_ev = app.clone();
    let tts_cancel = Arc::clone(&state.tts_cancel);
    let turn_cancel = Arc::clone(&state.turn_cancel);
    let current_state_ev = Arc::clone(&state.current_agent_state);
    let stt = Arc::clone(&state.stt);
    let deepgram_stt = Arc::clone(&state.deepgram_stt);
    let last_voice_timing = Arc::clone(&state.last_voice_timing);
    let turn_running = Arc::clone(&state.turn_running);
    let active_ws: Arc<Mutex<Option<ActiveDeepgramWs>>> = Arc::new(Mutex::new(None));

    let on_event: Arc<dyn Fn(HandsFreeEvent) + Send + Sync> = Arc::new(move |ev| match ev {
        HandsFreeEvent::WakeWordDetected { score } => {
            eprintln!("[voice] wake word detectada (score={score:.2})");
            let _ = app_for_ev.emit("voice:wake_word", true);
            *lock_unpoisoned(&current_state_ev) = AgentState::Listening;
            let _ = app_for_ev.emit("agent:state", AgentState::Listening);
        }
        HandsFreeEvent::WakeWindowExpired => {
            let _ = app_for_ev.emit("voice:wake_word", false);
            if !turn_running.load(Ordering::SeqCst) {
                *lock_unpoisoned(&current_state_ev) = AgentState::Idle;
                let _ = app_for_ev.emit("agent:state", AgentState::Idle);
            }
        }
        HandsFreeEvent::SpeechStarted { barge_in } => {
            if barge_in {
                let st = *lock_unpoisoned(&current_state_ev);
                if matches!(
                    st,
                    AgentState::AwaitingConfirmation | AgentState::Acting | AgentState::Verifying
                ) {
                    return;
                }
                cancel_tts(&turn_cancel);
                cancel_tts(&tts_cancel);
                let _ = app_for_ev.emit("voice:barge_in", ());
            }
            *lock_unpoisoned(&current_state_ev) = AgentState::Listening;
            let _ = app_for_ev.emit("agent:state", AgentState::Listening);

            // Abrir Deepgram WebSocket en paralelo mientras el usuario habla (0 créditos en silencio).
            if deepgram_stt.has_api_key() {
                let (pcm_tx, mut pcm_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<i16>>();
                let dg = Arc::clone(&deepgram_stt);
                let app_ws = app_for_ev.clone();
                let result_handle = tauri::async_runtime::spawn(async move {
                    let cur_lang = app_ws
                        .try_state::<AppState>()
                        .map(|s| lock_unpoisoned(&s.settings).language)
                        .unwrap_or(Language::Es);
                    let app_interim = app_ws.clone();
                    let on_interim: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |partial| {
                        let _ = app_interim.emit("voice:interim_transcript", partial);
                    });
                    let Some(session_res) = dg.start_stream(cur_lang, Some(on_interim)).await else {
                        return Err(VoiceError::Process("Deepgram sin clave".into()));
                    };
                    let session = session_res?;
                    while let Some(chunk) = pcm_rx.recv().await {
                        session.try_send_pcm(&chunk);
                    }
                    session.finish().await
                });
                *lock_unpoisoned(&active_ws) = Some(ActiveDeepgramWs {
                    pcm_tx,
                    result_handle,
                });
            }
        }
        HandsFreeEvent::SpeechAudioChunk(pcm) => {
            if let Some(ref ws) = *lock_unpoisoned(&active_ws) {
                let _ = ws.pcm_tx.send(pcm);
            }
        }
        HandsFreeEvent::UtteranceReady { wav_bytes, eot_at } => {
            let stt_clone = Arc::clone(&stt);
            let app_clone = app_for_ev.clone();
            let timing_clone = Arc::clone(&last_voice_timing);
            let turn_running_clone = Arc::clone(&turn_running);
            let state_clone = Arc::clone(&current_state_ev);
            let ws_taken = lock_unpoisoned(&active_ws).take();

            tauri::async_runtime::spawn(async move {
                let Some(app_state) = app_clone.try_state::<AppState>() else {
                    return;
                };
                let cur_lang = lock_unpoisoned(&app_state.settings).language;
                let stt_start = Instant::now();

                let ws_transcript = if let Some(ws) = ws_taken {
                    drop(ws.pcm_tx);
                    match ws.result_handle.await {
                        Ok(Ok(text)) if !text.trim().is_empty() => {
                            eprintln!(
                                "[perf] stt={}ms mode=deepgram_ws model=nova-3",
                                stt_start.elapsed().as_millis()
                            );
                            Some(text)
                        }
                        Ok(Err(err)) => {
                            eprintln!("[perf] deepgram ws fallback a REST/local: {err}");
                            None
                        }
                        _ => None,
                    }
                } else {
                    None
                };

                let transcript = match ws_transcript {
                    Some(t) => t,
                    None => match stt_clone.transcribe(wav_bytes, cur_lang).await {
                        Ok(t) => t,
                        Err(err) => {
                            let _ =
                                app_clone.emit("agent:error", format_voice_error(&err, cur_lang));
                            *lock_unpoisoned(&state_clone) = AgentState::Idle;
                            let _ = app_clone.emit("agent:state", AgentState::Idle);
                            return;
                        }
                    },
                };

                let stt_ms = stt_start.elapsed().as_millis() as u64;
                let trimmed = transcript.trim().to_string();
                if trimmed.is_empty() {
                    *lock_unpoisoned(&state_clone) = AgentState::Idle;
                    let _ = app_clone.emit("agent:state", AgentState::Idle);
                    return;
                }

                let _ = app_clone.emit("voice:transcript", trimmed.clone());
                *lock_unpoisoned(&timing_clone) = Some((eot_at, stt_ms));

                // Esperar brevemente si el turno anterior aún se está cerrando tras un barge-in.
                for _ in 0..20 {
                    if !turn_running_clone.load(Ordering::SeqCst) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }

                if let Err(err_msg) =
                    spawn_agent_turn_with_mode(trimmed, &app_clone, &app_state, Some("hands_free"))
                {
                    let _ = app_clone.emit("agent:error", err_msg);
                }
            });
        }
        HandsFreeEvent::Error(msg) => {
            *lock_unpoisoned(&active_ws) = None;
            let _ = app_for_ev.emit("agent:error", msg);
            let _ = app_for_ev.emit("voice:hands_free_state", false);
        }
    });

    state
        .hands_free
        .start(
            config,
            HandsFreeCallbacks {
                is_assistant_speaking,
                is_barge_in_blocked,
                on_event,
            },
        )
        .map_err(|err| format_voice_error(&err, lang))?;

    let _ = app.emit("voice:hands_free_state", true);
    Ok(true)
}

#[tauri::command]
pub fn get_wake_word_status(state: State<'_, AppState>) -> WakeWordStatus {
    let dir = state.voice_models.wakeword_dir();
    let active_model = state
        .voice_models
        .active_wakeword_model()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()));
    WakeWordStatus {
        ready: state.voice_models.wakeword_ready(),
        active_model,
        custom_model_path: dir.join("hey_companion.onnx").to_string_lossy().to_string(),
    }
}

#[tauri::command]
pub async fn download_wake_word_models(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<WakeWordStatus, String> {
    let ui_lang = lock_unpoisoned(&state.settings).language;
    let wake_manager = VoiceModelManager::new(state.voice_models.wakeword_dir());
    let specs = [OWW_MELSPEC_SPEC, OWW_EMBEDDING_SPEC, OWW_HEY_JARVIS_SPEC];

    for spec in &specs {
        if wake_manager.models_dir().join(spec.filename).is_file() {
            continue;
        }
        let app_handle = app.clone();
        let asset_id = spec.id.to_string();
        wake_manager
            .download_asset(spec, move |downloaded, total| {
                let _ = app_handle.emit(
                    "voice:download_progress",
                    VoiceDownloadProgressPayload {
                        asset_id: asset_id.clone(),
                        downloaded,
                        total,
                    },
                );
            })
            .await
            .map_err(|err| format_voice_error(&err, ui_lang))?;
    }

    Ok(get_wake_word_status(state))
}

#[tauri::command]
pub fn get_voice_diagnostics(state: State<'_, AppState>) -> VoiceDiagnostics {
    let (whisper_backend, whisper_model) = state.stt.diagnostics();
    VoiceDiagnostics {
        hands_free_active: state.hands_free.is_active(),
        whisper_backend,
        whisper_model,
        vad_ready: true,
    }
}

#[tauri::command]
pub fn has_deepgram_api_key(state: State<'_, AppState>) -> bool {
    state.deepgram_stt.has_api_key()
}

#[tauri::command]
pub fn save_deepgram_api_key(api_key: String, state: State<'_, AppState>) -> Result<bool, String> {
    let lang = lock_unpoisoned(&state.settings).language;
    let trimmed = api_key.trim().to_string();
    if trimmed.is_empty() {
        state
            .secret_store
            .delete_deepgram_api_key()
            .map_err(|_| format_storage_error(lang))?;
        state.deepgram_stt.set_api_key(None);
        return Ok(false);
    }

    state
        .secret_store
        .set_deepgram_api_key(&trimmed)
        .map_err(|_| format_storage_error(lang))?;
    state.deepgram_stt.set_api_key(Some(trimmed));
    Ok(true)
}

#[tauri::command]
pub fn stop_agent(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    emergency_stop(
        &app,
        &state.orchestrator,
        &state.tts_cancel,
        &state.turn_cancel,
        &state.hands_free,
        &state.control_border_active,
        &state.highlight_active,
    );
    Ok(())
}

#[tauri::command]
pub fn get_latency_summary() -> LatencySummary {
    let records = read_jsonl(&TurnLatencyTracker::default_log_path());
    compute_summary(&records)
}

#[tauri::command]
pub async fn download_voice_pack(
    lang: Language,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<VoicePackStatus, String> {
    let ui_lang = lock_unpoisoned(&state.settings).language;
    let specs = match lang {
        Language::Es => [WHISPER_BASE_SPEC, PIPER_ES_ES_MODEL, PIPER_ES_ES_CONFIG],
        Language::En => [WHISPER_BASE_SPEC, PIPER_EN_US_MODEL, PIPER_EN_US_CONFIG],
    };

    for spec in &specs {
        if state.voice_models.models_dir().join(spec.filename).is_file() {
            continue;
        }
        let app_handle = app.clone();
        let asset_id = spec.id.to_string();
        state
            .voice_models
            .download_asset(spec, move |downloaded, total| {
                let _ = app_handle.emit(
                    "voice:download_progress",
                    VoiceDownloadProgressPayload {
                        asset_id: asset_id.clone(),
                        downloaded,
                        total,
                    },
                );
            })
            .await
            .map_err(|err| format_voice_error(&err, ui_lang))?;
    }

    Ok(state.voice_models.status())
}

#[tauri::command]
pub fn get_voice_pack_status(state: State<'_, AppState>) -> VoicePackStatus {
    state.voice_models.status()
}

pub(crate) fn emergency_stop(
    app: &AppHandle,
    orchestrator: &AgentOrchestrator,
    tts_cancel: &Mutex<CancellationToken>,
    turn_cancel: &Mutex<CancellationToken>,
    hands_free: &HandsFreeController,
    control_border_active: &AtomicBool,
    highlight_active: &AtomicBool,
) {
    hands_free.stop();
    orchestrator.abort();
    cancel_tts(turn_cancel);
    cancel_tts(tts_cancel);
    control_border_active.store(false, Ordering::SeqCst);
    highlight_active.store(false, Ordering::SeqCst);
    hide_overlay(app);
    let _ = app.emit("voice:hands_free_state", false);
    let _ = app.emit("overlay:control_border", false);
    let _ = app.emit("overlay:clear", ());
    let _ = app.emit("agent:state", AgentState::Aborted);
}

pub(crate) fn cancel_tts(tts_cancel: &Mutex<CancellationToken>) {
    let mut guard = lock_unpoisoned(tts_cancel);
    guard.cancel();
    *guard = CancellationToken::new();
}

fn replace_tts_token(tts_cancel: &Mutex<CancellationToken>) -> CancellationToken {
    let mut guard = lock_unpoisoned(tts_cancel);
    guard.cancel();
    let next = CancellationToken::new();
    *guard = next.clone();
    next
}

fn spawn_agent_turn(text: String, app: &AppHandle, state: &AppState) -> Result<(), String> {
    spawn_agent_turn_with_mode(text, app, state, None)
}

fn spawn_agent_turn_with_mode(
    text: String,
    app: &AppHandle,
    state: &AppState,
    turn_mode_override: Option<&str>,
) -> Result<(), String> {
    let settings = lock_unpoisoned(&state.settings).clone();
    let lang = settings.language;

    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        return Ok(());
    }

    // Comandos vocales instantáneos para controlar el avatar sin costo de LLM ni captura.
    if let Some(avatar_cmd) = match_avatar_voice_command(&trimmed) {
        let mut updated = settings.clone();
        let reply = match avatar_cmd {
            AvatarVoiceCommand::SetAlwaysOnTop(false) => {
                updated.avatar.always_on_top = false;
                match lang {
                    Language::Es => "Listo, ya no me superpongo sobre tus ventanas.",
                    Language::En => "Done, I'm no longer staying on top of your windows.",
                }
            }
            AvatarVoiceCommand::SetAlwaysOnTop(true) => {
                updated.avatar.always_on_top = true;
                match lang {
                    Language::Es => "Listo, vuelvo a quedar siempre encima.",
                    Language::En => "Done, I'm back to staying on top.",
                }
            }
            AvatarVoiceCommand::Hide => {
                updated.avatar.enabled = false;
                match lang {
                    Language::Es => "Listo, oculté el avatar.",
                    Language::En => "Done, I hid the avatar.",
                }
            }
            AvatarVoiceCommand::Show => {
                updated.avatar.enabled = true;
                match lang {
                    Language::Es => "Listo, aquí estoy de nuevo.",
                    Language::En => "Done, I'm back on screen.",
                }
            }
            AvatarVoiceCommand::SetLocked(true) => {
                updated.avatar.locked = true;
                match lang {
                    Language::Es => "Listo, bloqueé la posición del avatar.",
                    Language::En => "Done, the avatar position is now locked.",
                }
            }
            AvatarVoiceCommand::SetLocked(false) => {
                updated.avatar.locked = false;
                match lang {
                    Language::Es => "Listo, desbloqueé el avatar para que puedas moverlo.",
                    Language::En => "Done, the avatar is unlocked so you can move it.",
                }
            }
            AvatarVoiceCommand::SetSitMode(true) => {
                updated.avatar.vrm_sit_mode = true;
                match lang {
                    Language::Es => "Listo, me quedo sentada.",
                    Language::En => "Okay, I'll stay seated.",
                }
            }
            AvatarVoiceCommand::SetSitMode(false) => {
                updated.avatar.vrm_sit_mode = false;
                match lang {
                    Language::Es => "Listo, ya me puse de pie.",
                    Language::En => "Okay, I'm standing back up.",
                }
            }
        };

        let _ = state.settings_store.save(&updated);
        let avatar_cfg = updated.avatar.clone();
        let voice_id = updated.voice_id.clone();
        *lock_unpoisoned(&state.settings) = updated;
        sync_avatar_window(app, &avatar_cfg);

        let reply_string = reply.to_string();
        let _ = app.emit(
            "agent:message",
            AssistantMessagePayload {
                text: reply_string.clone(),
                speech: Some(reply_string.clone()),
            },
        );
        let tts_token = replace_tts_token(&state.tts_cancel);
        let tts = Arc::clone(&state.tts);
        let app_clone = app.clone();
        let current_state_ref = Arc::clone(&state.current_agent_state);
        tauri::async_runtime::spawn(async move {
            *lock_unpoisoned(&current_state_ref) = AgentState::Speaking;
            let _ = app_clone.emit("agent:state", AgentState::Speaking);
            if let Err(err) = tts.speak(&reply_string, &voice_id, tts_token).await {
                eprintln!("TTS de confirmación de avatar omitido: {err}");
            }
            *lock_unpoisoned(&current_state_ref) = AgentState::Idle;
            let _ = app_clone.emit("agent:state", AgentState::Idle);
        });
        return Ok(());
    }

    if require_provider(&state.provider, lang).is_err() {
        return Err(missing_api_key_message(lang));
    }

    let model_id = settings
        .model_id
        .ok_or_else(|| missing_model_message(lang))?;

    let turn_guard = TurnRunningGuard::try_acquire(&state.turn_running)
        .ok_or_else(|| turn_already_running_message(lang))?;

    let voice_timing = lock_unpoisoned(&state.last_voice_timing)
        .take()
        .filter(|(t_eot, _)| t_eot.elapsed() < Duration::from_secs(5));
    let (t_eot, default_mode) = match voice_timing {
        Some((ts, _)) => (ts, "ptt"),
        None => (Instant::now(), "text"),
    };
    let turn_mode = turn_mode_override.unwrap_or(default_mode);
    let metrics = TurnLatencyTracker::new(turn_mode, &model_id, t_eot);
    if let Some((_, stt_ms)) = voice_timing {
        metrics.set_stt_ms(stt_ms);
    }

    let turn_token = replace_tts_token(&state.turn_cancel);
    let tts_token = replace_tts_token(&state.tts_cancel);
    let (speech_tx, speech_rx) = tokio::sync::mpsc::channel::<String>(32);

    let orchestrator = Arc::clone(&state.orchestrator);
    let tts = Arc::clone(&state.tts);
    let tts_cancel_for_emit = Arc::clone(&state.tts_cancel);
    let control_border_active = Arc::clone(&state.control_border_active);
    let highlight_active = Arc::clone(&state.highlight_active);
    let current_agent_state = Arc::clone(&state.current_agent_state);
    let voice_id = settings.voice_id;
    let mode = settings.mode;
    let speed = settings.mouse_speed;
    let app_handle = app.clone();
    let last_terminal_state = Arc::new(Mutex::new(AgentState::Idle));
    let spoke_started = Arc::new(AtomicBool::new(false));

    // Spawn warm streaming TTS consumer bound to this turn's token.
    let tts_engine_stream = Arc::clone(&tts);
    let tts_voice_stream = voice_id.clone();
    let tts_token_stream = tts_token.clone();
    let tts_metrics = Arc::clone(&metrics);
    let tts_app_handle = app.clone();
    let spoke_started_for_cb = Arc::clone(&spoke_started);
    let current_state_for_tts = Arc::clone(&current_agent_state);
    let tts_task = tauri::async_runtime::spawn(async move {
        let on_first_audio: Box<dyn FnOnce() + Send> = Box::new(move || {
            spoke_started_for_cb.store(true, Ordering::SeqCst);
            tts_metrics.record_first_audio();
            *lock_unpoisoned(&current_state_for_tts) = AgentState::Speaking;
            let _ = tts_app_handle.emit("agent:state", AgentState::Speaking);
        });
        if let Err(err) = tts_engine_stream
            .speak_stream(&tts_voice_stream, speech_rx, tts_token_stream, Some(on_first_audio))
            .await
        {
            eprintln!("TTS stream playback skipped/failed: {err}");
        }
    });

    let emit_speech_tx = speech_tx.clone();
    let terminal_state_for_emit = Arc::clone(&last_terminal_state);
    let current_state_for_emit = Arc::clone(&current_agent_state);
    let emit: Arc<dyn Fn(AgentEvent) + Send + Sync> = Arc::new(move |event| match event {
        AgentEvent::StateChanged(agent_state) => {
            *lock_unpoisoned(&terminal_state_for_emit) = agent_state;
            *lock_unpoisoned(&current_state_for_emit) = agent_state;
            let _ = app_handle.emit("agent:state", agent_state);
        }
        AgentEvent::AssistantTextDelta(delta) => {
            let _ = app_handle.emit("agent:text_delta", delta);
        }
        AgentEvent::AssistantMessage { text, speech } => {
            let speech_to_play = speech.clone().filter(|s| !s.trim().is_empty());
            let _ = app_handle.emit(
                "agent:message",
                AssistantMessagePayload { text, speech },
            );
            if let Some(speak_text) = speech_to_play {
                if emit_speech_tx.try_send(speak_text.clone()).is_err() {
                    let token = replace_tts_token(&tts_cancel_for_emit);
                    let tts_engine = Arc::clone(&tts);
                    let voice = voice_id.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(err) = tts_engine.speak(&speak_text, &voice, token).await {
                            eprintln!("TTS playback skipped/failed: {err}");
                        }
                    });
                }
            }
        }
        AgentEvent::ConfirmationRequested {
            id,
            summary,
            reason,
        } => {
            let _ = app_handle.emit(
                "agent:confirmation",
                ConfirmationRequestedPayload {
                    id,
                    summary,
                    reason,
                },
            );
        }
        AgentEvent::Error(message) => {
            let _ = app_handle.emit("agent:error", message);
        }
        AgentEvent::Highlight {
            bbox,
            monitor,
            message,
            step_done_button,
        } => {
            highlight_active.store(true, Ordering::SeqCst);
            let logical_bbox = if let Some(target_monitor) =
                position_and_show_overlay(&app_handle, Some(monitor))
            {
                physical_bbox_to_logical(bbox, &target_monitor)
            } else {
                physical_bbox_to_logical(bbox, &monitor)
            };
            let _ = app_handle.emit(
                "overlay:highlight",
                OverlayHighlightPayload {
                    bbox: logical_bbox,
                    message,
                    step_done_button,
                },
            );
        }
        AgentEvent::ClearOverlay => {
            highlight_active.store(false, Ordering::SeqCst);
            let _ = app_handle.emit("overlay:clear", ());
            if !control_border_active.load(Ordering::SeqCst) {
                hide_overlay(&app_handle);
            }
        }
        AgentEvent::ControlBorder(active) => {
            control_border_active.store(active, Ordering::SeqCst);
            if active {
                let _ = position_and_show_overlay(&app_handle, None);
            }
            let _ = app_handle.emit("overlay:control_border", active);
            if !active && !highlight_active.load(Ordering::SeqCst) {
                hide_overlay(&app_handle);
            }
        }
    });

    let metrics_for_log = Arc::clone(&metrics);
    let app_for_finish = app.clone();
    let final_state_ref = Arc::clone(&last_terminal_state);
    let current_state_for_finish = Arc::clone(&state.current_agent_state);
    let opts = TurnOptions {
        cancel: turn_token.clone(),
        speech_tx: Some(speech_tx),
        metrics: Some(metrics),
    };

    tauri::async_runtime::spawn(async move {
        let _turn_guard = turn_guard;
        orchestrator
            .run_turn_with_options(trimmed, mode, lang, model_id, speed, emit, opts)
            .await;

        let _ = tts_task.await;

        let final_state = *lock_unpoisoned(&final_state_ref);
        if spoke_started.load(Ordering::SeqCst)
            && matches!(final_state, AgentState::Idle | AgentState::Speaking)
            && !turn_token.is_cancelled()
        {
            *lock_unpoisoned(&current_state_for_finish) = AgentState::Idle;
            let _ = app_for_finish.emit("agent:state", AgentState::Idle);
        }

        if let Err(err) = metrics_for_log.append_jsonl(&TurnLatencyTracker::default_log_path()) {
            eprintln!("No se pudo guardar métrica de latencia: {err}");
        }
    });

    Ok(())
}

fn active_monitor_geometry() -> Option<MonitorGeometry> {
    let mut cursor = POINT::default();
    unsafe { GetCursorPos(&mut cursor) }.ok()?;
    let monitor = Monitor::from_point(cursor.x, cursor.y).ok()?;
    Some(MonitorGeometry {
        origin_x: monitor.x().ok()?,
        origin_y: monitor.y().ok()?,
        physical_width: monitor.width().ok()?,
        physical_height: monitor.height().ok()?,
        dpi_scale: monitor.scale_factor().ok()?,
    })
}

#[tauri::command]
pub fn set_dock_size(app: AppHandle, width: u32, height: u32) -> Result<(), String> {
    let clamped_w = width.clamp(380, 900) as f64;
    let clamped_h = height.clamp(200, 860) as f64;
    if let Some(dock) = app.get_webview_window("dock") {
        dock.set_size(LogicalSize::new(clamped_w, clamped_h))
            .map_err(|_| String::new())?;
    }
    Ok(())
}

fn position_and_show_overlay(
    app: &AppHandle,
    monitor_override: Option<MonitorGeometry>,
) -> Option<MonitorGeometry> {
    let monitor = monitor_override.or_else(active_monitor_geometry);
    if let Some(overlay) = app.get_webview_window("overlay") {
        if let Some(ref m) = monitor {
            let _ = overlay.set_position(PhysicalPosition::new(m.origin_x, m.origin_y));
            let _ = overlay.set_size(PhysicalSize::new(m.physical_width, m.physical_height));
        }
        let _ = overlay.set_ignore_cursor_events(true);
        let _ = overlay.show();
    }
    monitor
}

fn hide_overlay(app: &AppHandle) {
    if let Some(overlay) = app.get_webview_window("overlay") {
        let _ = overlay.hide();
    }
}

fn require_provider(
    slot: &RwLock<Option<Arc<dyn LlmProvider>>>,
    lang: Language,
) -> Result<Arc<dyn LlmProvider>, String> {
    read_unpoisoned(slot)
        .as_ref()
        .map(Arc::clone)
        .ok_or_else(|| missing_api_key_message(lang))
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

fn read_unpoisoned<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(|err| err.into_inner())
}

fn write_unpoisoned<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(|err| err.into_inner())
}

fn empty_api_key_message(lang: Language) -> String {
    match lang {
        Language::Es => "Por favor, escribe tu clave de API antes de continuar.".into(),
        Language::En => "Please enter your API key before continuing.".into(),
    }
}

fn missing_api_key_message(lang: Language) -> String {
    match lang {
        Language::Es => "Aún no configuraste tu clave de API. Agrégala en la configuración.".into(),
        Language::En => "You haven't configured your API key yet. Please add it in settings.".into(),
    }
}

fn missing_model_message(lang: Language) -> String {
    match lang {
        Language::Es => "Elige un modelo en la configuración antes de enviar un mensaje.".into(),
        Language::En => "Please choose a model in settings before sending a message.".into(),
    }
}

fn no_vision_models_message(lang: Language) -> String {
    match lang {
        Language::Es => "No encontramos modelos con visión disponibles para tu cuenta.".into(),
        Language::En => "We couldn't find any vision models available for your account.".into(),
    }
}

fn turn_already_running_message(lang: Language) -> String {
    match lang {
        Language::Es => {
            "Ya estoy atendiendo tu pedido anterior. Espera un momento o pulsa Detener.".into()
        }
        Language::En => {
            "I'm already working on your previous request. Please wait a moment or press Stop."
                .into()
        }
    }
}

fn invalid_hotkey_message(lang: Language) -> String {
    match lang {
        Language::Es => {
            "El atajo de teclado no es válido. Prueba algo como Ctrl+Shift+Space o Alt+Space."
                .into()
        }
        Language::En => {
            "That keyboard shortcut isn't valid. Try something like Ctrl+Shift+Space or Alt+Space."
                .into()
        }
    }
}

fn hotkey_registration_error_message(lang: Language) -> String {
    match lang {
        Language::Es => {
            "No pudimos registrar ese atajo de teclado porque otra aplicación lo está usando o no está disponible. Elige otro."
                .into()
        }
        Language::En => {
            "We couldn't register that keyboard shortcut because another app may be using it or it isn't available. Please choose another one."
                .into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advance_guide_step_prompt_returns_exact_bilingual_text() {
        assert_eq!(
            advance_guide_step_prompt(Language::Es),
            "Ya hice ese paso. Mira la pantalla de nuevo y dime el siguiente paso."
        );
        assert_eq!(
            advance_guide_step_prompt(Language::En),
            "I completed that step. Look at the screen again and guide me to the next step."
        );
    }

    #[test]
    fn overlay_highlight_payload_serializes_camel_case() {
        let payload = OverlayHighlightPayload {
            bbox: Rect {
                x: 10,
                y: 20,
                width: 100,
                height: 40,
            },
            message: "Haz clic aquí".into(),
            step_done_button: true,
        };

        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(json["stepDoneButton"], true);
        assert_eq!(json["message"], "Haz clic aquí");
        assert_eq!(json["bbox"]["x"], 10);
        assert_eq!(json["bbox"]["width"], 100);
        assert!(json.get("step_done_button").is_none());
    }

    #[test]
    fn error_formatters_hide_raw_technical_details() {
        let voice_errors = [
            VoiceError::SidecarMissing("whisper-cli.exe HTTP 401 os error 2".into()),
            VoiceError::ChecksumMismatch {
                expected: "abcd".into(),
                actual: "HTTP 500 errno 5".into(),
            },
            VoiceError::Download("HTTP 401 Unauthorized os error 10054".into()),
            VoiceError::Audio("errno 16 device busy HTTP 401".into()),
            VoiceError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "os error 2 errno 2",
            )),
            VoiceError::Process("exit code 1 os error 3 HTTP 401".into()),
        ];

        for lang in [Language::Es, Language::En] {
            let storage_msg = format_storage_error(lang);
            assert!(!storage_msg.trim().is_empty());
            assert_no_technical_leaks(&storage_msg);

            let mut rendered = Vec::new();
            for err in &voice_errors {
                let msg = format_voice_error(err, lang);
                assert!(!msg.trim().is_empty());
                assert_no_technical_leaks(&msg);
                rendered.push(msg);
            }

            assert_ne!(rendered[0], rendered[1]);
            assert_ne!(rendered[0], rendered[2]);
            assert_ne!(rendered[0], rendered[3]);
            assert_ne!(rendered[1], rendered[2]);
            assert_ne!(rendered[1], rendered[3]);
            assert_ne!(rendered[2], rendered[3]);
        }
    }

    #[test]
    fn physical_bbox_to_logical_handles_negative_origin_and_dpi() {
        let monitor = MonitorGeometry {
            origin_x: -2880,
            origin_y: -180,
            physical_width: 2880,
            physical_height: 1620,
            dpi_scale: 1.5,
        };
        let bbox = Rect {
            x: -2580,
            y: 120,
            width: 300,
            height: 90,
        };
        let logical = physical_bbox_to_logical(bbox, &monitor);
        assert_eq!(
            logical,
            Rect {
                x: 200,
                y: 200,
                width: 200,
                height: 60,
            }
        );

        let fallback = MonitorGeometry {
            dpi_scale: 0.0,
            ..monitor
        };
        let unscaled = physical_bbox_to_logical(bbox, &fallback);
        assert_eq!(
            unscaled,
            Rect {
                x: 300,
                y: 300,
                width: 300,
                height: 90,
            }
        );
    }

    #[test]
    fn turn_running_guard_prevents_overlap_and_releases_on_drop() {
        let flag = Arc::new(AtomicBool::new(false));
        let guard = TurnRunningGuard::try_acquire(&flag).expect("first acquire should succeed");
        assert!(flag.load(Ordering::SeqCst));
        assert!(TurnRunningGuard::try_acquire(&flag).is_none());

        drop(guard);
        assert!(!flag.load(Ordering::SeqCst));

        // Reset also occurs when unwinding from a panic inside the task.
        let flag_for_panic = Arc::clone(&flag);
        let result = std::panic::catch_unwind(move || {
            let _guard =
                TurnRunningGuard::try_acquire(&flag_for_panic).expect("re-acquire should succeed");
            assert!(flag_for_panic.load(Ordering::SeqCst));
            panic!("simulated turn panic");
        });
        assert!(result.is_err());
        assert!(!flag.load(Ordering::SeqCst));

        for lang in [Language::Es, Language::En] {
            let msg = turn_already_running_message(lang);
            assert!(!msg.trim().is_empty());
            assert_no_technical_leaks(&msg);
        }
    }

    #[test]
    fn parse_hotkey_str_accepts_valid_and_rejects_invalid() {
        assert!(parse_hotkey_str("Ctrl+Shift+Space", Language::Es).is_ok());
        assert!(parse_hotkey_str("Alt+Space", Language::En).is_ok());
        assert!(parse_hotkey_str("  Ctrl+Shift+Space  ", Language::Es).is_ok());

        for bad in ["invalid-hotkey", "", "   "] {
            let es_err = parse_hotkey_str(bad, Language::Es).expect_err("expected invalid ES error");
            let en_err = parse_hotkey_str(bad, Language::En).expect_err("expected invalid EN error");
            assert!(!es_err.trim().is_empty());
            assert!(!en_err.trim().is_empty());
            assert_no_technical_leaks(&es_err);
            assert_no_technical_leaks(&en_err);
            assert!(!es_err.contains("Shortcut"));
            assert!(!en_err.contains("Shortcut"));
            assert!(!es_err.contains("Parse"));
            assert!(!en_err.contains("Parse"));
        }
    }

    fn assert_no_technical_leaks(msg: &str) {
        let upper = msg.to_uppercase();
        assert!(!upper.contains("HTTP"), "leaked HTTP in: {msg}");
        assert!(!msg.contains("401"), "leaked 401 in: {msg}");
        assert!(!upper.contains("ERRNO"), "leaked errno in: {msg}");
        assert!(!upper.contains("OS ERROR"), "leaked os error in: {msg}");
    }
}
