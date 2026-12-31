pub mod agent;
pub mod avatar;
pub mod commands;
pub mod input;
pub mod provider;
pub mod safety;
pub mod storage;
pub mod vision;
pub mod voice;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::Instant;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tokio_util::sync::CancellationToken;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowDisplayAffinity, SetWindowsHookExW,
    TranslateMessage, KBDLLHOOKSTRUCT, MSG, WDA_EXCLUDEFROMCAPTURE, WH_KEYBOARD_LL, WM_KEYDOWN,
    WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::agent::{AgentOrchestrator, AgentState};
use crate::avatar::AvatarAssetStore;
use crate::commands::{
    emergency_stop, parse_hotkey_str, sync_avatar_window, AppState, UnconfiguredProvider,
    DEFAULT_HOTKEY,
};
use crate::input::{AbortMonitor, Win32InputController};
use crate::provider::opencode_go::OpenCodeGoProvider;
use crate::provider::LlmProvider;
use crate::storage::{KeyringSecretStore, Language, SecretStore, SettingsStore};
use crate::vision::capture::ActiveMonitorCapture;
use crate::vision::uia::WindowsUiaReader;
use crate::vision::ScreenContextWatcher;
use crate::voice::{
    AudioRecorder, DeepgramStt, HandsFreeController, HybridStt, PiperSidecarTts, SttEngine,
    TtsEngine, VoiceModelManager, WhisperSidecarStt,
};

struct EscapeHookContext {
    abort_monitor: Arc<AbortMonitor>,
    notify_tx: mpsc::SyncSender<()>,
    started_at: Instant,
}

static ESCAPE_HOOK_CONTEXT: OnceLock<EscapeHookContext> = OnceLock::new();
static ESCAPE_DOWN: AtomicBool = AtomicBool::new(false);
const AVATAR_LOCK_HOTKEY: &str = "Ctrl+Shift+A";

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let settings_store = SettingsStore::new(SettingsStore::default_path());
    let mut initial_settings = settings_store.load();
    let initial_lang = initial_settings.language;

    let initial_hotkey = match parse_hotkey_str(&initial_settings.hotkey, initial_lang) {
        Ok(shortcut) => shortcut,
        Err(_) => {
            initial_settings.hotkey = DEFAULT_HOTKEY.to_string();
            parse_hotkey_str(DEFAULT_HOTKEY, initial_lang).expect("DEFAULT_HOTKEY must be valid")
        }
    };

    let initial_reasoning_mode = initial_settings.reasoning_mode;
    let initial_voice_id = initial_settings.voice_id.clone();
    let secret_store: Arc<dyn SecretStore> = Arc::new(KeyringSecretStore::new());
    let initial_provider: Option<Arc<dyn LlmProvider>> = secret_store
        .get_api_key()
        .ok()
        .flatten()
        .filter(|key| !key.trim().is_empty())
        .map(|key| {
            let p = OpenCodeGoProvider::new(key);
            p.set_reasoning_mode(initial_reasoning_mode);
            Arc::new(p) as Arc<dyn LlmProvider>
        });

    let orchestrator_provider: Arc<dyn LlmProvider> = initial_provider
        .clone()
        .unwrap_or_else(|| Arc::new(UnconfiguredProvider));

    let abort_monitor = Arc::new(AbortMonitor::new());
    let screen_capture = Arc::new(ActiveMonitorCapture);
    let uia_reader = Arc::new(WindowsUiaReader);
    let exclude_pid = std::process::id();
    let context_watcher = Arc::new(ScreenContextWatcher::new(
        Arc::clone(&screen_capture) as _,
        Arc::clone(&uia_reader) as _,
        exclude_pid,
    ));
    let context_watcher_for_setup = Arc::clone(&context_watcher);

    let orchestrator = Arc::new(
        AgentOrchestrator::new(
            orchestrator_provider,
            screen_capture,
            uia_reader,
            Arc::new(Win32InputController),
            Arc::clone(&abort_monitor),
            exclude_pid,
        )
        .with_context_watcher(context_watcher),
    );

    let initial_deepgram_key = secret_store.get_deepgram_api_key().ok().flatten();
    let deepgram_stt = Arc::new(DeepgramStt::new(initial_deepgram_key));
    let provider_slot: Arc<RwLock<Option<Arc<dyn LlmProvider>>>> =
        Arc::new(RwLock::new(initial_provider));
    let models_dir = VoiceModelManager::default_dir();
    let voice_models = Arc::new(VoiceModelManager::new(models_dir.clone()));
    let recorder = Arc::new(AudioRecorder::new());
    let hands_free = Arc::new(HandsFreeController::new());
    let local_stt: Arc<dyn SttEngine> = Arc::new(WhisperSidecarStt::new(models_dir.clone(), None));
    let stt: Arc<dyn SttEngine> = Arc::new(HybridStt::new(Arc::clone(&deepgram_stt), local_stt));
    let tts = Arc::new(PiperSidecarTts::new(models_dir, None));
    let tts_for_warmup = Arc::clone(&tts);
    let tts_for_meter = Arc::clone(&tts);
    let tts_cancel = Arc::new(Mutex::new(CancellationToken::new()));
    let turn_cancel = Arc::new(Mutex::new(CancellationToken::new()));
    let current_agent_state = Arc::new(Mutex::new(AgentState::Idle));
    let last_voice_timing = Arc::new(Mutex::new(None));
    let control_border_active = Arc::new(AtomicBool::new(false));
    let highlight_active = Arc::new(AtomicBool::new(false));
    let avatar_store = Arc::new(AvatarAssetStore::new(AvatarAssetStore::default_dir()));
    let initial_avatar = initial_settings.avatar.clone();

    let app_state = AppState {
        settings_store,
        settings: Mutex::new(initial_settings),
        registered_hotkey: Mutex::new(None),
        secret_store,
        provider: provider_slot,
        orchestrator: Arc::clone(&orchestrator),
        abort_monitor: Arc::clone(&abort_monitor),
        recorder,
        hands_free: Arc::clone(&hands_free),
        voice_models,
        deepgram_stt,
        stt,
        tts,
        tts_cancel: Arc::clone(&tts_cancel),
        turn_cancel: Arc::clone(&turn_cancel),
        current_agent_state,
        last_voice_timing,
        control_border_active: Arc::clone(&control_border_active),
        highlight_active: Arc::clone(&highlight_active),
        turn_running: Arc::new(AtomicBool::new(false)),
        avatar_store,
    };

    let avatar_lock_shortcut = parse_hotkey_str(AVATAR_LOCK_HOTKEY, initial_lang)
        .expect("AVATAR_LOCK_HOTKEY must be valid");
    let avatar_lock_shortcut_for_handler = avatar_lock_shortcut;

    tauri::Builder::default()
        .manage(app_state)
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        if *shortcut == avatar_lock_shortcut_for_handler {
                            toggle_avatar_lock(app);
                        } else {
                            toggle_dock_window(app);
                        }
                    }
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            commands::get_settings,
            commands::save_settings,
            commands::validate_and_save_api_key,
            commands::list_models,
            commands::get_usage,
            commands::start_voice_input,
            commands::stop_voice_input,
            commands::set_hands_free_active,
            commands::get_voice_diagnostics,
            commands::has_deepgram_api_key,
            commands::save_deepgram_api_key,
            commands::get_wake_word_status,
            commands::download_wake_word_models,
            commands::send_text_message,
            commands::advance_guide_step,
            commands::respond_confirmation,
            commands::stop_agent,
            commands::download_voice_pack,
            commands::get_voice_pack_status,
            commands::get_latency_summary,
            commands::set_dock_size,
            commands::save_avatar_asset,
            commands::load_avatar_asset,
            commands::delete_avatar_asset,
            commands::set_avatar_position,
            commands::set_avatar_locked,
            commands::set_avatar_always_on_top,
            commands::set_avatar_size,
            commands::set_avatar_sit_mode,
            commands::set_avatar_rotation,
            commands::toggle_avatar_visible,
            commands::toggle_dock_from_avatar,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();

            if let Some(dock) = app.get_webview_window("dock") {
                exclude_window_from_capture(&dock);
            }
            if let Some(overlay) = app.get_webview_window("overlay") {
                exclude_window_from_capture(&overlay);
                let _ = overlay.set_ignore_cursor_events(true);
            }
            if let Some(avatar) = app.get_webview_window("avatar") {
                exclude_window_from_capture(&avatar);
                sync_avatar_window(&handle, &initial_avatar);
            }

            let meter_handle = handle.clone();
            tts_for_meter.set_audio_level_callback(Arc::new(move |level: f32| {
                let _ = meter_handle.emit_to("avatar", "avatar:audio_level", level);
            }));

            if let Err(err) = setup_system_tray(&handle, initial_lang) {
                eprintln!("No se pudo crear el icono de bandeja: {err}");
            }

            if let Err(err) = app.global_shortcut().register(initial_hotkey) {
                eprintln!("No se pudo registrar el atajo global configurado: {err}");
            } else if let Some(state) = app.try_state::<AppState>() {
                *state.registered_hotkey.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(initial_hotkey);
            }

            if let Err(err) = app.global_shortcut().register(avatar_lock_shortcut) {
                eprintln!("No se pudo registrar el atajo de bloqueo de avatar ({AVATAR_LOCK_HOTKEY}): {err}");
            }

            tts_for_warmup.warmup(&initial_voice_id);
            context_watcher_for_setup.start();

            start_escape_hook(
                handle,
                Arc::clone(&abort_monitor),
                Arc::clone(&orchestrator),
                Arc::clone(&tts_cancel),
                Arc::clone(&turn_cancel),
                Arc::clone(&hands_free),
                Arc::clone(&control_border_active),
                Arc::clone(&highlight_active),
            );

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error al iniciar la aplicación AI Companion");
}

fn exclude_window_from_capture(window: &tauri::WebviewWindow) {
    if let Ok(raw_hwnd) = window.hwnd() {
        let hwnd = HWND(raw_hwnd.0);
        let _ = unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) };
    }
}

fn setup_system_tray(app: &AppHandle, lang: Language) -> tauri::Result<()> {
    let (
        open_label,
        avatar_toggle_label,
        avatar_top_label,
        avatar_lock_label,
        settings_label,
        quit_label,
    ) = match lang {
        Language::Es => (
            "Abrir",
            "Mostrar / Ocultar avatar",
            "Avatar siempre encima",
            "Bloquear / Desbloquear avatar",
            "Configuración",
            "Salir",
        ),
        Language::En => (
            "Open",
            "Show / Hide avatar",
            "Toggle avatar always on top",
            "Lock / Unlock avatar",
            "Settings",
            "Quit",
        ),
    };

    let open_item = MenuItem::with_id(app, "open", open_label, true, None::<&str>)?;
    let avatar_toggle_item =
        MenuItem::with_id(app, "avatar_toggle", avatar_toggle_label, true, None::<&str>)?;
    let avatar_top_item =
        MenuItem::with_id(app, "avatar_top", avatar_top_label, true, None::<&str>)?;
    let avatar_lock_item =
        MenuItem::with_id(app, "avatar_lock", avatar_lock_label, true, None::<&str>)?;
    let settings_item = MenuItem::with_id(app, "settings", settings_label, true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", quit_label, true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &open_item,
            &avatar_toggle_item,
            &avatar_top_item,
            &avatar_lock_item,
            &settings_item,
            &quit_item,
        ],
    )?;

    let mut builder = TrayIconBuilder::new()
        .menu(&menu)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_dock_window(app),
            "avatar_toggle" => {
                if let Some(state) = app.try_state::<AppState>() {
                    let mut updated = state
                        .settings
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    updated.avatar.enabled = !updated.avatar.enabled;
                    let _ = state.settings_store.save(&updated);
                    let cfg = updated.avatar.clone();
                    *state.settings.lock().unwrap_or_else(|e| e.into_inner()) = updated;
                    sync_avatar_window(app, &cfg);
                }
            }
            "avatar_top" => {
                if let Some(state) = app.try_state::<AppState>() {
                    let mut updated = state
                        .settings
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    updated.avatar.always_on_top = !updated.avatar.always_on_top;
                    let _ = state.settings_store.save(&updated);
                    let cfg = updated.avatar.clone();
                    *state.settings.lock().unwrap_or_else(|e| e.into_inner()) = updated;
                    sync_avatar_window(app, &cfg);
                }
            }
            "avatar_lock" => {
                if let Some(state) = app.try_state::<AppState>() {
                    let mut updated = state
                        .settings
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    updated.avatar.locked = !updated.avatar.locked;
                    let _ = state.settings_store.save(&updated);
                    let cfg = updated.avatar.clone();
                    *state.settings.lock().unwrap_or_else(|e| e.into_inner()) = updated;
                    sync_avatar_window(app, &cfg);
                }
            }
            "settings" => {
                show_dock_window(app);
                let _ = app.emit("ui:open_settings", ());
            }
            "quit" => app.exit(0),
            _ => {}
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    builder.build(app)?;
    Ok(())
}

fn toggle_avatar_lock(app: &AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        let mut updated = state
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        updated.avatar.locked = !updated.avatar.locked;
        let _ = state.settings_store.save(&updated);
        let cfg = updated.avatar.clone();
        *state.settings.lock().unwrap_or_else(|e| e.into_inner()) = updated;
        sync_avatar_window(app, &cfg);
    }
}

fn toggle_dock_window(app: &AppHandle) {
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
}

fn show_dock_window(app: &AppHandle) {
    if let Some(dock) = app.get_webview_window("dock") {
        let _ = dock.show();
        let _ = dock.unminimize();
        let _ = dock.set_focus();
    }
}

fn start_escape_hook(
    app: AppHandle,
    abort_monitor: Arc<AbortMonitor>,
    orchestrator: Arc<AgentOrchestrator>,
    tts_cancel: Arc<Mutex<CancellationToken>>,
    turn_cancel: Arc<Mutex<CancellationToken>>,
    hands_free: Arc<HandsFreeController>,
    control_border_active: Arc<AtomicBool>,
    highlight_active: Arc<AtomicBool>,
) {
    let (notify_tx, notify_rx) = mpsc::sync_channel::<()>(8);

    if ESCAPE_HOOK_CONTEXT
        .set(EscapeHookContext {
            abort_monitor,
            notify_tx,
            started_at: Instant::now(),
        })
        .is_err()
    {
        return;
    }

    // Worker separado para no bloquear nunca el callback del hook de teclado Win32.
    thread::spawn(move || {
        while notify_rx.recv().is_ok() {
            emergency_stop(
                &app,
                &orchestrator,
                &tts_cancel,
                &turn_cancel,
                &hands_free,
                &control_border_active,
                &highlight_active,
            );
        }
    });

    thread::spawn(|| unsafe {
        let Ok(_hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), None, 0)
        else {
            eprintln!("No se pudo instalar el detector global de doble Esc.");
            return;
        };

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}

fn should_record_escape(is_down: bool, was_down: bool) -> bool {
    is_down && !was_down
}

unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && lparam.0 != 0 {
        let msg_id = wparam.0 as u32;
        if msg_id == WM_KEYDOWN
            || msg_id == WM_SYSKEYDOWN
            || msg_id == WM_KEYUP
            || msg_id == WM_SYSKEYUP
        {
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            if kb.vkCode == u32::from(VK_ESCAPE.0) {
                if msg_id == WM_KEYDOWN || msg_id == WM_SYSKEYDOWN {
                    let was_down = ESCAPE_DOWN.swap(true, Ordering::SeqCst);
                    if should_record_escape(true, was_down) {
                        if let Some(ctx) = ESCAPE_HOOK_CONTEXT.get() {
                            let now_ms = ctx.started_at.elapsed().as_millis() as u64;
                            if ctx.abort_monitor.record_escape_press(now_ms) {
                                let _ = ctx.notify_tx.try_send(());
                            }
                        }
                    }
                } else {
                    ESCAPE_DOWN.store(false, Ordering::SeqCst);
                }
            }
        }
    }

    CallNextHookEx(None, code, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_escape_keydown_is_suppressed_until_keyup() {
        assert!(should_record_escape(true, false));
        assert!(!should_record_escape(true, true));
        assert!(!should_record_escape(false, true));
        assert!(!should_record_escape(false, false));

        let escape_down = AtomicBool::new(false);
        let handle_key = |is_down: bool| -> bool {
            if is_down {
                let was_down = escape_down.swap(true, Ordering::SeqCst);
                should_record_escape(true, was_down)
            } else {
                escape_down.store(false, Ordering::SeqCst);
                false
            }
        };

        // First press records; auto-repeat keydowns while held are ignored until keyup.
        assert!(handle_key(true));
        assert!(!handle_key(true));
        assert!(!handle_key(true));
        assert!(!handle_key(false));
        assert!(handle_key(true));
    }
}
