pub mod fast_path;
pub mod prompts;
pub mod tools;

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::input::{AbortMonitor, InputAction, InputController, InputError};
use crate::provider::{
    ChatMessage, ContentPart, LlmProvider, MessageContent, ProviderError, StreamEvent, TurnRequest,
};
use crate::safety::{SafetyDecision, SafetyGuard};
use crate::storage::{CompanionMode, Language, MouseSpeed};
use crate::vision::{
    render_set_of_mark, MonitorGeometry, PreparedObservation, Rect, ScreenCapture,
    ScreenContextWatcher, UiAutomationReader, UiElement,
};
use crate::voice::{SentenceChunker, TurnLatencyTracker};

pub use fast_path::{
    google_search_url, match_fast_action, open_url_safely, youtube_search_url, FastAction,
};
pub use prompts::{format_ui_elements_context, system_prompt};
pub use tools::{parse_input_action, resolve_allowed_app, tools_for_mode, AllowedAppTarget};

pub const MAX_AUTONOMOUS_STEPS: usize = 15;
pub const MAX_CONSECUTIVE_FAILURES: usize = 4;
const CONFIRMATION_POLL_MS: u64 = 25;
const MAX_HISTORY_MESSAGES: usize = 40;
#[cfg(not(test))]
const APP_LAUNCH_SETTLE_MS: u64 = 1200;
#[cfg(test)]
const APP_LAUNCH_SETTLE_MS: u64 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentState {
    Idle,
    Listening,
    Capturing,
    Thinking,
    Guiding,
    AwaitingConfirmation,
    Acting,
    Verifying,
    Speaking,
    Aborted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentEvent {
    StateChanged(AgentState),
    AssistantTextDelta(String),
    AssistantMessage {
        text: String,
        speech: Option<String>,
    },
    Highlight {
        bbox: Rect,
        monitor: MonitorGeometry,
        message: String,
        step_done_button: bool,
    },
    ClearOverlay,
    ControlBorder(bool),
    ConfirmationRequested {
        id: String,
        summary: String,
        reason: String,
    },
    Error(String),
}

pub struct AgentOrchestrator {
    provider: Mutex<Arc<dyn LlmProvider>>,
    screen: Arc<dyn ScreenCapture>,
    uia: Arc<dyn UiAutomationReader>,
    input: Arc<dyn InputController>,
    abort: Arc<AbortMonitor>,
    exclude_pid: u32,
    context_watcher: Option<Arc<ScreenContextWatcher>>,
    password_check: Arc<dyn Fn(u32) -> bool + Send + Sync>,
    app_launcher: Arc<dyn Fn(AllowedAppTarget) -> Result<(), String> + Send + Sync>,
    session_id: Mutex<String>,
    history: Mutex<Vec<ChatMessage>>,
    pending_confirmation: Mutex<Option<oneshot::Sender<bool>>>,
}

#[derive(Default)]
pub struct TurnOptions {
    pub cancel: CancellationToken,
    pub speech_tx: Option<mpsc::Sender<String>>,
    pub metrics: Option<Arc<TurnLatencyTracker>>,
}

impl AgentOrchestrator {
    pub fn new(
        provider: Arc<dyn LlmProvider>,
        screen: Arc<dyn ScreenCapture>,
        uia: Arc<dyn UiAutomationReader>,
        input: Arc<dyn InputController>,
        abort: Arc<AbortMonitor>,
        exclude_pid: u32,
    ) -> Self {
        Self {
            provider: Mutex::new(provider),
            screen,
            uia,
            input,
            abort,
            exclude_pid,
            context_watcher: None,
            password_check: Arc::new(crate::vision::uia::is_focused_element_password),
            app_launcher: Arc::new(launch_allowed_app),
            session_id: Mutex::new(Uuid::new_v4().to_string()),
            history: Mutex::new(Vec::new()),
            pending_confirmation: Mutex::new(None),
        }
    }

    pub fn with_context_watcher(mut self, watcher: Arc<ScreenContextWatcher>) -> Self {
        self.context_watcher = Some(watcher);
        self
    }

    #[cfg(test)]
    pub fn with_password_check(
        mut self,
        check: Arc<dyn Fn(u32) -> bool + Send + Sync>,
    ) -> Self {
        self.password_check = check;
        self
    }

    #[cfg(test)]
    pub fn with_app_launcher(
        mut self,
        launcher: Arc<dyn Fn(AllowedAppTarget) -> Result<(), String> + Send + Sync>,
    ) -> Self {
        self.app_launcher = launcher;
        self
    }

    pub fn set_provider(&self, provider: Arc<dyn LlmProvider>) {
        *lock_unpoisoned(&self.provider) = provider;
    }

    pub fn resolve_confirmation(&self, approved: bool) {
        if let Some(tx) = lock_unpoisoned(&self.pending_confirmation).take() {
            let _ = tx.send(approved);
        }
    }

    pub fn abort(&self) {
        self.abort.trigger();
        if let Some(tx) = lock_unpoisoned(&self.pending_confirmation).take() {
            let _ = tx.send(false);
        }
    }

    pub fn reset_session(&self) {
        *lock_unpoisoned(&self.session_id) = Uuid::new_v4().to_string();
        lock_unpoisoned(&self.history).clear();
        if let Some(tx) = lock_unpoisoned(&self.pending_confirmation).take() {
            let _ = tx.send(false);
        }
    }

    pub async fn run_turn(
        &self,
        user_text: String,
        mode: CompanionMode,
        lang: Language,
        model_id: String,
        speed: MouseSpeed,
        emit: Arc<dyn Fn(AgentEvent) + Send + Sync>,
    ) {
        self.run_turn_with_options(
            user_text,
            mode,
            lang,
            model_id,
            speed,
            emit,
            TurnOptions::default(),
        )
        .await;
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn run_turn_with_options(
        &self,
        user_text: String,
        mode: CompanionMode,
        lang: Language,
        model_id: String,
        speed: MouseSpeed,
        emit: Arc<dyn Fn(AgentEvent) + Send + Sync>,
        opts: TurnOptions,
    ) {
        self.abort.reset();
        if self.abort.is_aborted() || opts.cancel.is_cancelled() {
            if let Some(ref m) = opts.metrics {
                m.mark_cancelled();
            }
            if self.abort.is_aborted() {
                emit_abort(&emit);
            }
            return;
        }

        // Fast-path local en modo Auto: ejecuta comandos determinísticos en < 50 ms sin captura ni LLM.
        if mode == CompanionMode::Auto {
            if let Some(fast) = match_fast_action(&user_text, lang) {
                let (ok, message) = match fast {
                    FastAction::OpenApp {
                        target,
                        display_name,
                    } => {
                        let launcher = Arc::clone(&self.app_launcher);
                        let res = tokio::task::spawn_blocking(move || launcher(target))
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()));
                        let msg = match lang {
                            Language::Es => format!("Listo, abriendo {display_name}."),
                            Language::En => format!("Done, opening {display_name}."),
                        };
                        (res.is_ok(), msg)
                    }
                    FastAction::OpenUrl { url, message } => {
                        let res = tokio::task::spawn_blocking(move || open_url_safely(&url))
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()));
                        (res.is_ok(), message)
                    }
                };
                if ok {
                    if let Some(ref w) = self.context_watcher {
                        w.invalidate();
                    }
                    if let Some(ref m) = opts.metrics {
                        m.record_context(0, true);
                    }
                    emit(AgentEvent::AssistantMessage {
                        text: message.clone(),
                        speech: Some(message.clone()),
                    });
                    emit(AgentEvent::ClearOverlay);
                    emit(AgentEvent::ControlBorder(false));
                    emit(AgentEvent::StateChanged(AgentState::Idle));
                    self.record_text_turn(&user_text, &message);
                    return;
                }
            }
        }

        let provider = Arc::clone(&*lock_unpoisoned(&self.provider));
        let session_id = lock_unpoisoned(&self.session_id).clone();
        let tools = tools_for_mode(mode);
        let sys_prompt = system_prompt(mode, lang);

        let mut turn_messages = lock_unpoisoned(&self.history).clone();

        let capture_start = std::time::Instant::now();
        let cached_obs = self
            .context_watcher
            .as_ref()
            .and_then(|w| w.get_fresh(Duration::from_millis(2500)));

        let mut observation = if let Some(obs) = cached_obs {
            if let Some(ref m) = opts.metrics {
                m.record_context(capture_start.elapsed().as_millis() as u64, true);
            }
            obs
        } else {
            emit(AgentEvent::StateChanged(AgentState::Capturing));
            match self.capture_and_prepare().await {
                Ok(obs) => {
                    if let Some(ref m) = opts.metrics {
                        m.record_context(capture_start.elapsed().as_millis() as u64, false);
                    }
                    if let Some(ref w) = self.context_watcher {
                        if let Some((hwnd, title)) = w.current_window_info() {
                            w.update_cache(obs.clone(), hwnd, title);
                        }
                    }
                    obs
                }
                Err(err_msg) => {
                    emit(AgentEvent::Error(capture_error_message(lang, &err_msg)));
                    emit(AgentEvent::ControlBorder(false));
                    emit(AgentEvent::StateChanged(AgentState::Idle));
                    return;
                }
            }
        };

        let user_prompt = format!("{user_text}\n\n{}", observation.ui_context);
        turn_messages.push(ChatMessage {
            role: "user".into(),
            content: Some(MessageContent::Parts(vec![
                ContentPart::Text(user_prompt),
                ContentPart::ImageJpegBase64(observation.image_base64.clone()),
            ])),
            tool_calls: vec![],
            tool_call_id: None,
        });

        let mut autonomous_steps_in_batch: usize = 0;
        let mut llm_iterations_in_batch: usize = 0;
        let mut consecutive_failures: usize = 0;
        let mut border_active = false;
        let mut spoke_via_stream = false;

        loop {
            if self.abort.is_aborted() || opts.cancel.is_cancelled() {
                if let Some(ref m) = opts.metrics {
                    m.mark_cancelled();
                }
                if self.abort.is_aborted() {
                    emit_abort(&emit);
                }
                return;
            }

            if consecutive_failures >= MAX_CONSECUTIVE_FAILURES
                || llm_iterations_in_batch >= MAX_AUTONOMOUS_STEPS * 2
            {
                let notice = repeated_failures_message(lang);
                emit(AgentEvent::AssistantMessage {
                    text: notice.clone(),
                    speech: if spoke_via_stream {
                        None
                    } else {
                        Some(notice.clone())
                    },
                });
                emit(AgentEvent::ControlBorder(false));
                emit(AgentEvent::StateChanged(AgentState::Idle));
                self.record_text_turn(&user_text, &notice);
                return;
            }
            llm_iterations_in_batch += 1;

            emit(AgentEvent::StateChanged(AgentState::Thinking));
            let request = TurnRequest {
                model_id: model_id.clone(),
                session_id: session_id.clone(),
                system_prompt: sys_prompt.clone(),
                messages: strip_old_screenshots(&turn_messages),
                tools: tools.clone(),
                max_tokens: Some(400),
            };

            let llm_start = std::time::Instant::now();
            if let Some(ref m) = opts.metrics {
                m.mark_llm_start();
            }

            let (ev_tx, mut ev_rx) = mpsc::channel::<StreamEvent>(64);
            let cancel_for_stream = opts.cancel.clone();
            let cancel_for_consumer = opts.cancel.clone();
            let emit_for_consumer = Arc::clone(&emit);
            let speech_tx_for_consumer = opts.speech_tx.clone();
            let metrics_for_consumer = opts.metrics.clone();

            let stream_chat = mode != CompanionMode::Auto;
            let stream_fut = provider.stream_turn(request, cancel_for_stream, ev_tx);
            let consumer_fut = async move {
                let mut chunker = SentenceChunker::new();
                let mut iter_spoke = false;
                while let Some(ev) = ev_rx.recv().await {
                    match ev {
                        StreamEvent::TextDelta(delta) => {
                            if let Some(ref m) = metrics_for_consumer {
                                m.record_llm_first_token();
                            }
                            if !stream_chat {
                                continue;
                            }
                            emit_for_consumer(AgentEvent::AssistantTextDelta(delta.clone()));
                            if let Some(ref stx) = speech_tx_for_consumer {
                                if !cancel_for_consumer.is_cancelled() {
                                    for sentence in chunker.push(&delta) {
                                        if let Some(ref m) = metrics_for_consumer {
                                            m.record_first_sentence();
                                        }
                                        if stx.send(sentence).await.is_ok() {
                                            iter_spoke = true;
                                        }
                                    }
                                }
                            }
                        }
                        StreamEvent::ToolCallStarted { .. } | StreamEvent::Completed(_) => {}
                    }
                }
                if stream_chat && !cancel_for_consumer.is_cancelled() {
                    if let Some(tail) = chunker.finish() {
                        if let Some(ref stx) = speech_tx_for_consumer {
                            if let Some(ref m) = metrics_for_consumer {
                                m.record_first_sentence();
                            }
                            if stx.send(tail).await.is_ok() {
                                iter_spoke = true;
                            }
                        }
                    }
                }
                iter_spoke
            };

            let (stream_res, iter_spoke) = tokio::join!(stream_fut, consumer_fut);
            if iter_spoke {
                spoke_via_stream = true;
            }
            if let Some(ref m) = opts.metrics {
                m.record_llm_done();
            }

            let response = match stream_res {
                Ok(resp) => {
                    let tool_names: Vec<&str> =
                        resp.tool_calls.iter().map(|t| t.name.as_str()).collect();
                    eprintln!(
                        "[perf] llm={}ms model={} iter={} tools={} [{}]",
                        llm_start.elapsed().as_millis(),
                        model_id,
                        llm_iterations_in_batch,
                        resp.tool_calls.len(),
                        tool_names.join(",")
                    );
                    resp
                }
                Err(ProviderError::Cancelled) => {
                    if let Some(ref m) = opts.metrics {
                        m.mark_cancelled();
                    }
                    if self.abort.is_aborted() {
                        emit_abort(&emit);
                    }
                    return;
                }
                Err(err) => {
                    emit(AgentEvent::Error(err.user_message(lang)));
                    emit(AgentEvent::ControlBorder(false));
                    emit(AgentEvent::StateChanged(AgentState::Idle));
                    return;
                }
            };

            if self.abort.is_aborted() || opts.cancel.is_cancelled() {
                if let Some(ref m) = opts.metrics {
                    m.mark_cancelled();
                }
                if self.abort.is_aborted() {
                    emit_abort(&emit);
                }
                return;
            }

            turn_messages.push(ChatMessage {
                role: "assistant".into(),
                content: response.text.clone().map(MessageContent::Text),
                tool_calls: response.tool_calls.clone(),
                tool_call_id: None,
            });

            if response.tool_calls.is_empty() {
                let text = response
                    .text
                    .unwrap_or_else(|| default_done_message(lang));
                emit(AgentEvent::AssistantMessage {
                    text: text.clone(),
                    speech: if spoke_via_stream {
                        None
                    } else {
                        Some(text.clone())
                    },
                });
                self.record_text_turn(&user_text, &text);
                emit(AgentEvent::ControlBorder(false));
                emit(AgentEvent::StateChanged(AgentState::Idle));
                return;
            }

            let mut took_action = false;
            let mut tool_results = Vec::new();

            for call in &response.tool_calls {
                if took_action {
                    tool_results.push(tool_result_msg(
                        &call.id,
                        json!({
                            "ok": false,
                            "skipped": "screen changed; re-observing first"
                        }),
                    ));
                    continue;
                }

                match call.name.as_str() {
                    "highlight_and_explain" => {
                        let message = extract_string_arg(&call.arguments, "message")
                            .or_else(|| response.text.clone())
                            .unwrap_or_default();
                        let speech = extract_string_arg(&call.arguments, "speech");
                        let bbox = resolve_highlight_bbox(
                            &call.arguments,
                            &observation.snapshot.elements,
                            &observation.screen.monitor,
                        );
                        emit(AgentEvent::Highlight {
                            bbox,
                            monitor: observation.screen.monitor,
                            message: message.clone(),
                            step_done_button: mode == CompanionMode::Guide,
                        });
                        emit(AgentEvent::AssistantMessage {
                            text: message.clone(),
                            speech: if spoke_via_stream { None } else { speech },
                        });
                        if border_active {
                            emit(AgentEvent::ControlBorder(false));
                        }
                        emit(AgentEvent::StateChanged(AgentState::Guiding));
                        self.record_text_turn(&user_text, &message);
                        return;
                    }
                    "ask_user" => {
                        let message = extract_string_arg(&call.arguments, "message")
                            .or_else(|| extract_string_arg(&call.arguments, "question"))
                            .or_else(|| response.text.clone())
                            .unwrap_or_default();
                        let speech = extract_string_arg(&call.arguments, "speech");
                        emit(AgentEvent::AssistantMessage {
                            text: message.clone(),
                            speech: if spoke_via_stream { None } else { speech },
                        });
                        emit(AgentEvent::ControlBorder(false));
                        emit(AgentEvent::StateChanged(AgentState::Idle));
                        self.record_text_turn(&user_text, &message);
                        return;
                    }
                    "finish" => {
                        let message = extract_string_arg(&call.arguments, "message")
                            .or_else(|| extract_string_arg(&call.arguments, "summary"))
                            .or_else(|| response.text.clone())
                            .unwrap_or_else(|| default_done_message(lang));
                        let speech = extract_string_arg(&call.arguments, "speech");
                        emit(AgentEvent::AssistantMessage {
                            text: message.clone(),
                            speech: if spoke_via_stream { None } else { speech },
                        });
                        emit(AgentEvent::ClearOverlay);
                        emit(AgentEvent::ControlBorder(false));
                        emit(AgentEvent::StateChanged(AgentState::Idle));
                        self.record_text_turn(&user_text, &message);
                        return;
                    }
                    "request_confirmation" => {
                        let summary = extract_string_arg(&call.arguments, "summary")
                            .unwrap_or_else(|| default_confirm_summary(lang));
                        let reason = extract_string_arg(&call.arguments, "reason")
                            .unwrap_or_else(|| default_confirm_reason(lang));
                        let approved = self.await_confirmation(summary, reason, &emit).await;
                        if self.abort.is_aborted() {
                            emit_abort(&emit);
                            return;
                        }
                        tool_results.push(tool_result_msg(
                            &call.id,
                            json!({ "approved": approved }),
                        ));
                        if !approved {
                            let cancelled = cancelled_by_user_message(lang);
                            emit(AgentEvent::AssistantMessage {
                                text: cancelled.clone(),
                                speech: None,
                            });
                            emit(AgentEvent::ClearOverlay);
                            emit(AgentEvent::ControlBorder(false));
                            emit(AgentEvent::StateChanged(AgentState::Idle));
                            self.record_text_turn(&user_text, &cancelled);
                            return;
                        }
                    }
                    "open_url" | "search_youtube" | "search_web" => {
                        if mode == CompanionMode::Guide {
                            emit(AgentEvent::Error(guide_mode_blocked_message(lang)));
                            emit(AgentEvent::ControlBorder(false));
                            emit(AgentEvent::ClearOverlay);
                            emit(AgentEvent::StateChanged(AgentState::Idle));
                            return;
                        }
                        let (url, default_msg) = match call.name.as_str() {
                            "search_youtube" => {
                                let q = extract_string_arg(&call.arguments, "query")
                                    .unwrap_or_default();
                                let msg = match lang {
                                    Language::Es => format!("Buscando «{q}» en YouTube."),
                                    Language::En => format!("Searching YouTube for \"{q}\"."),
                                };
                                (youtube_search_url(&q), msg)
                            }
                            "search_web" => {
                                let q = extract_string_arg(&call.arguments, "query")
                                    .unwrap_or_default();
                                let msg = match lang {
                                    Language::Es => format!("Buscando «{q}» en Google."),
                                    Language::En => format!("Searching Google for \"{q}\"."),
                                };
                                (google_search_url(&q), msg)
                            }
                            _ => {
                                let raw =
                                    extract_string_arg(&call.arguments, "url").unwrap_or_default();
                                let msg = match lang {
                                    Language::Es => "Listo, abriendo el enlace.".into(),
                                    Language::En => "Done, opening the link.".into(),
                                };
                                (raw, msg)
                            }
                        };

                        let open_res = tokio::task::spawn_blocking(move || open_url_safely(&url))
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()));
                        match open_res {
                            Ok(()) => {
                                if let Some(ref w) = self.context_watcher {
                                    w.invalidate();
                                }
                                let msg = extract_string_arg(&call.arguments, "done_message")
                                    .filter(|s| !s.trim().is_empty())
                                    .unwrap_or(default_msg);
                                emit(AgentEvent::AssistantMessage {
                                    text: msg.clone(),
                                    speech: if spoke_via_stream {
                                        None
                                    } else {
                                        Some(msg.clone())
                                    },
                                });
                                emit(AgentEvent::ClearOverlay);
                                emit(AgentEvent::ControlBorder(false));
                                emit(AgentEvent::StateChanged(AgentState::Idle));
                                self.record_text_turn(&user_text, &msg);
                                return;
                            }
                            Err(err) => {
                                consecutive_failures += 1;
                                tool_results.push(tool_result_msg(
                                    &call.id,
                                    json!({ "ok": false, "error": err }),
                                ));
                                continue;
                            }
                        }
                    }
                    "open_app" => {
                        if mode == CompanionMode::Guide {
                            emit(AgentEvent::Error(guide_mode_blocked_message(lang)));
                            emit(AgentEvent::ControlBorder(false));
                            emit(AgentEvent::ClearOverlay);
                            emit(AgentEvent::StateChanged(AgentState::Idle));
                            return;
                        }
                        let raw_app = extract_string_arg(&call.arguments, "app").unwrap_or_default();
                        let Some(target) = resolve_allowed_app(&raw_app) else {
                            consecutive_failures += 1;
                            tool_results.push(tool_result_msg(
                                &call.id,
                                json!({ "ok": false, "error": "app not in allow-list" }),
                            ));
                            continue;
                        };
                        if self.abort.is_aborted() {
                            emit_abort(&emit);
                            return;
                        }
                        let launcher = Arc::clone(&self.app_launcher);
                        let launch_res = tokio::task::spawn_blocking(move || launcher(target))
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()));
                        match launch_res {
                            Ok(()) => {
                                if let Some(ref w) = self.context_watcher {
                                    w.invalidate();
                                }
                                if let Some(done_msg) =
                                    extract_string_arg(&call.arguments, "done_message")
                                        .filter(|s| !s.trim().is_empty())
                                {
                                    let speech = extract_string_arg(&call.arguments, "speech");
                                    emit(AgentEvent::AssistantMessage {
                                        text: done_msg.clone(),
                                        speech: if spoke_via_stream { None } else { speech },
                                    });
                                    emit(AgentEvent::ClearOverlay);
                                    emit(AgentEvent::ControlBorder(false));
                                    emit(AgentEvent::StateChanged(AgentState::Idle));
                                    self.record_text_turn(&user_text, &done_msg);
                                    return;
                                }

                                // Si el pedido tiene más pasos (ej. abrir Chrome y buscar en YouTube),
                                // esperar brevemente a que la ventana aparezca y continuar observando.
                                autonomous_steps_in_batch += 1;
                                consecutive_failures = 0;
                                took_action = true;
                                tool_results.push(tool_result_msg(
                                    &call.id,
                                    json!({ "ok": true, "app": raw_app }),
                                ));

                                tokio::select! {
                                    biased;
                                    _ = opts.cancel.cancelled() => {
                                        if let Some(ref m) = opts.metrics {
                                            m.mark_cancelled();
                                        }
                                        if self.abort.is_aborted() {
                                            emit_abort(&emit);
                                        }
                                        return;
                                    }
                                    _ = tokio::time::sleep(Duration::from_millis(APP_LAUNCH_SETTLE_MS)) => {}
                                }
                            }
                            Err(err) => {
                                consecutive_failures += 1;
                                tool_results.push(tool_result_msg(
                                    &call.id,
                                    json!({ "ok": false, "error": err }),
                                ));
                                continue;
                            }
                        }
                    }
                    "click" | "type_text" | "press_keys" | "scroll" => {
                        if mode == CompanionMode::Guide {
                            emit(AgentEvent::Error(guide_mode_blocked_message(lang)));
                            emit(AgentEvent::ControlBorder(false));
                            emit(AgentEvent::ClearOverlay);
                            emit(AgentEvent::StateChanged(AgentState::Idle));
                            return;
                        }

                        let Some(action) = parse_input_action(call) else {
                            consecutive_failures += 1;
                            tool_results.push(tool_result_msg(
                                &call.id,
                                json!({ "ok": false, "error": "invalid arguments" }),
                            ));
                            if consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                                let notice = repeated_failures_message(lang);
                                emit(AgentEvent::AssistantMessage {
                                    text: notice.clone(),
                                    speech: Some(notice.clone()),
                                });
                                emit(AgentEvent::ControlBorder(false));
                                emit(AgentEvent::StateChanged(AgentState::Idle));
                                self.record_text_turn(&user_text, &notice);
                                return;
                            }
                            continue;
                        };

                        if observation.snapshot.is_elevated {
                            let notice = elevated_window_message(lang);
                            emit(AgentEvent::AssistantMessage {
                                text: notice.clone(),
                                speech: Some(notice.clone()),
                            });
                            emit(AgentEvent::ControlBorder(false));
                            emit(AgentEvent::StateChanged(AgentState::Idle));
                            self.record_text_turn(&user_text, &notice);
                            return;
                        }

                        if autonomous_steps_in_batch >= MAX_AUTONOMOUS_STEPS {
                            let approved = self
                                .await_confirmation(
                                    step_limit_summary(lang),
                                    step_limit_reason(lang),
                                    &emit,
                                )
                                .await;
                            if self.abort.is_aborted() {
                                emit_abort(&emit);
                                return;
                            }
                            if !approved {
                                let paused = step_limit_paused_message(lang);
                                emit(AgentEvent::AssistantMessage {
                                    text: paused.clone(),
                                    speech: None,
                                });
                                emit(AgentEvent::ClearOverlay);
                                emit(AgentEvent::ControlBorder(false));
                                emit(AgentEvent::StateChanged(AgentState::Idle));
                                self.record_text_turn(&user_text, &paused);
                                return;
                            }
                            autonomous_steps_in_batch = 0;
                            llm_iterations_in_batch = 0;
                        }

                        let mut focused_is_password = observation.snapshot.focused_is_password;
                        if observation.from_cache
                            && matches!(action, InputAction::TypeText { .. })
                        {
                            // Invariante de seguridad: re-validar en tiempo real antes de escribir.
                            let exclude_pid = self.exclude_pid;
                            let check = Arc::clone(&self.password_check);
                            let live_pw = tokio::task::spawn_blocking(move || check(exclude_pid))
                                .await
                                .unwrap_or(false);
                            focused_is_password = focused_is_password || live_pw;
                        }

                        match SafetyGuard::evaluate(
                            &action,
                            &observation.snapshot.elements,
                            focused_is_password,
                            &observation.screen.monitor,
                        ) {
                            SafetyDecision::BlockPasswordField => {
                                let notice = password_blocked_message(lang);
                                emit(AgentEvent::AssistantMessage {
                                    text: notice.clone(),
                                    speech: Some(notice.clone()),
                                });
                                emit(AgentEvent::ControlBorder(false));
                                emit(AgentEvent::StateChanged(AgentState::Idle));
                                self.record_text_turn(&user_text, &notice);
                                return;
                            }
                            SafetyDecision::RequireConfirmation {
                                matched_verb,
                                element_label,
                            } => {
                                let approved = self
                                    .await_confirmation(
                                        risky_action_summary(lang, &element_label),
                                        risky_action_reason(lang, &matched_verb),
                                        &emit,
                                    )
                                    .await;
                                if self.abort.is_aborted() {
                                    emit_abort(&emit);
                                    return;
                                }
                                if !approved {
                                    let cancelled = cancelled_by_user_message(lang);
                                    emit(AgentEvent::AssistantMessage {
                                        text: cancelled.clone(),
                                        speech: None,
                                    });
                                    emit(AgentEvent::ClearOverlay);
                                    emit(AgentEvent::ControlBorder(false));
                                    emit(AgentEvent::StateChanged(AgentState::Idle));
                                    self.record_text_turn(&user_text, &cancelled);
                                    return;
                                }
                            }
                            SafetyDecision::Allow => {}
                        }

                        if self.abort.is_aborted() {
                            emit_abort(&emit);
                            return;
                        }

                        if !border_active {
                            emit(AgentEvent::ControlBorder(true));
                            border_active = true;
                        }

                        emit(AgentEvent::StateChanged(AgentState::Acting));
                        let input = Arc::clone(&self.input);
                        let action_to_run = action.clone();
                        let elements = observation.snapshot.elements.clone();
                        let monitor = observation.screen.monitor;
                        let abort = Arc::clone(&self.abort);
                        let exec_result = tokio::task::spawn_blocking(move || {
                            input.execute(&action_to_run, &elements, &monitor, speed, &abort)
                        })
                        .await
                        .unwrap_or_else(|e| Err(InputError::Win32(e.to_string())));

                        match exec_result {
                            Ok(()) => {
                                if self.abort.is_aborted() {
                                    emit_abort(&emit);
                                    return;
                                }
                                autonomous_steps_in_batch += 1;
                                consecutive_failures = 0;
                                took_action = true;
                                tool_results.push(tool_result_msg(&call.id, json!({ "ok": true })));

                                if let Some(done_msg) =
                                    extract_string_arg(&call.arguments, "done_message")
                                        .filter(|s| !s.trim().is_empty())
                                {
                                    emit(AgentEvent::AssistantMessage {
                                        text: done_msg.clone(),
                                        speech: if spoke_via_stream {
                                            None
                                        } else {
                                            extract_string_arg(&call.arguments, "speech")
                                        },
                                    });
                                    emit(AgentEvent::ClearOverlay);
                                    emit(AgentEvent::ControlBorder(false));
                                    emit(AgentEvent::StateChanged(AgentState::Idle));
                                    self.record_text_turn(&user_text, &done_msg);
                                    return;
                                }
                            }
                            Err(InputError::Aborted) => {
                                emit_abort(&emit);
                                return;
                            }
                            Err(err) => {
                                if self.abort.is_aborted() {
                                    emit_abort(&emit);
                                    return;
                                }
                                consecutive_failures += 1;
                                tool_results.push(tool_result_msg(
                                    &call.id,
                                    json!({ "ok": false, "error": err.to_string() }),
                                ));
                                if consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                                    let notice = repeated_failures_message(lang);
                                    emit(AgentEvent::AssistantMessage {
                                        text: notice.clone(),
                                        speech: Some(notice.clone()),
                                    });
                                    emit(AgentEvent::ControlBorder(false));
                                    emit(AgentEvent::StateChanged(AgentState::Idle));
                                    self.record_text_turn(&user_text, &notice);
                                    return;
                                }
                            }
                        }
                    }
                    _ => {
                        consecutive_failures += 1;
                        tool_results.push(tool_result_msg(
                            &call.id,
                            json!({ "ok": false, "error": "unknown tool" }),
                        ));
                        if consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                            let notice = repeated_failures_message(lang);
                            emit(AgentEvent::AssistantMessage {
                                text: notice.clone(),
                                speech: Some(notice.clone()),
                            });
                            emit(AgentEvent::ControlBorder(false));
                            emit(AgentEvent::StateChanged(AgentState::Idle));
                            self.record_text_turn(&user_text, &notice);
                            return;
                        }
                    }
                }
            }

            turn_messages.extend(tool_results);

            if took_action {
                if let Some(ref w) = self.context_watcher {
                    w.invalidate();
                }
                if self.abort.is_aborted() {
                    emit_abort(&emit);
                    return;
                }
                emit(AgentEvent::StateChanged(AgentState::Verifying));
                observation = match self.capture_and_prepare().await {
                    Ok(obs) => obs,
                    Err(err_msg) => {
                        emit(AgentEvent::Error(capture_error_message(lang, &err_msg)));
                        emit(AgentEvent::ControlBorder(false));
                        emit(AgentEvent::StateChanged(AgentState::Idle));
                        return;
                    }
                };
                turn_messages.push(ChatMessage {
                    role: "user".into(),
                    content: Some(MessageContent::Parts(vec![
                        ContentPart::Text(observation.ui_context.clone()),
                        ContentPart::ImageJpegBase64(observation.image_base64.clone()),
                    ])),
                    tool_calls: vec![],
                    tool_call_id: None,
                });
            }
        }
    }

    async fn capture_and_prepare(&self) -> Result<PreparedObservation, String> {
        let screen_capture = Arc::clone(&self.screen);
        let uia_reader = Arc::clone(&self.uia);
        let exclude_pid = self.exclude_pid;

        tokio::task::spawn_blocking(move || {
            let t0 = std::time::Instant::now();
            let screen = screen_capture
                .capture_active_monitor()
                .map_err(|e| e.to_string())?;
            let capture_ms = t0.elapsed().as_millis();

            let t1 = std::time::Instant::now();
            let snapshot = uia_reader
                .read_foreground_window(exclude_pid, &screen.monitor)
                .map_err(|e| e.to_string())?;
            let uia_ms = t1.elapsed().as_millis();

            let t2 = std::time::Instant::now();
            let image_bytes = if !snapshot.elements.is_empty() {
                render_set_of_mark(&screen.jpeg_bytes, &snapshot.elements, &screen.monitor)
                    .unwrap_or_else(|_| screen.jpeg_bytes.clone())
            } else {
                screen.jpeg_bytes.clone()
            };
            let som_ms = t2.elapsed().as_millis();

            let image_base64 = encode_base64(&image_bytes);
            let ui_context =
                format_ui_elements_context(&snapshot.elements, &snapshot.window_title);

            eprintln!(
                "[perf] capture={}ms uia={}ms som={}ms elems={} img_kb={}",
                capture_ms,
                uia_ms,
                som_ms,
                snapshot.elements.len(),
                image_bytes.len() / 1024
            );

            Ok(PreparedObservation {
                screen,
                snapshot,
                image_base64,
                ui_context,
                from_cache: false,
            })
        })
        .await
        .map_err(|e| e.to_string())?
    }

    async fn await_confirmation(
        &self,
        summary: String,
        reason: String,
        emit: &Arc<dyn Fn(AgentEvent) + Send + Sync>,
    ) -> bool {
        let (tx, mut rx) = oneshot::channel();
        {
            *lock_unpoisoned(&self.pending_confirmation) = Some(tx);
        }

        emit(AgentEvent::StateChanged(AgentState::AwaitingConfirmation));
        emit(AgentEvent::ConfirmationRequested {
            id: Uuid::new_v4().to_string(),
            summary,
            reason,
        });

        let approved = loop {
            if self.abort.is_aborted() {
                break false;
            }
            tokio::select! {
                res = &mut rx => {
                    break res.unwrap_or(false);
                }
                _ = tokio::time::sleep(Duration::from_millis(CONFIRMATION_POLL_MS)) => {}
            }
        };

        lock_unpoisoned(&self.pending_confirmation).take();
        approved && !self.abort.is_aborted()
    }

    fn record_text_turn(&self, user_text: &str, assistant_text: &str) {
        let mut history = lock_unpoisoned(&self.history);
        history.push(ChatMessage {
            role: "user".into(),
            content: Some(MessageContent::Text(user_text.to_string())),
            tool_calls: vec![],
            tool_call_id: None,
        });
        history.push(ChatMessage {
            role: "assistant".into(),
            content: Some(MessageContent::Text(assistant_text.to_string())),
            tool_calls: vec![],
            tool_call_id: None,
        });
        if history.len() > MAX_HISTORY_MESSAGES {
            let excess = history.len() - MAX_HISTORY_MESSAGES;
            history.drain(0..excess);
        }
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

fn launch_allowed_app(target: AllowedAppTarget) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    match target {
        AllowedAppTarget::Executable(exe) => std::process::Command::new("cmd")
            .args(["/C", "start", "", exe])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string()),
        AllowedAppTarget::Uri(uri) => std::process::Command::new("cmd")
            .args(["/C", "start", "", uri])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string()),
        AllowedAppTarget::Shortcut(path) => {
            // explorer.exe abre accesos directos .lnk / .url de forma nativa sin pasar por cmd.
            std::process::Command::new("explorer.exe")
                .arg(path)
                .spawn()
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
    }
}

fn emit_abort(emit: &Arc<dyn Fn(AgentEvent) + Send + Sync>) {
    emit(AgentEvent::ControlBorder(false));
    emit(AgentEvent::ClearOverlay);
    emit(AgentEvent::StateChanged(AgentState::Aborted));
}

fn tool_result_msg(tool_call_id: &str, payload: Value) -> ChatMessage {
    ChatMessage {
        role: "tool".into(),
        content: Some(MessageContent::Text(payload.to_string())),
        tool_calls: vec![],
        tool_call_id: Some(tool_call_id.to_string()),
    }
}

fn extract_string_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn resolve_highlight_bbox(args: &Value, elements: &[UiElement], monitor: &MonitorGeometry) -> Rect {
    if let Some(id) = args
        .get("element_id")
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok())
    {
        if let Some(el) = elements.iter().find(|e| e.id == id) {
            return el.bbox;
        }
    }

    if let Some(obj) = args.get("bbox_norm").and_then(Value::as_object) {
        if let (Some(x), Some(y), Some(w), Some(h)) = (
            obj.get("x").and_then(Value::as_f64),
            obj.get("y").and_then(Value::as_f64),
            obj.get("width").and_then(Value::as_f64),
            obj.get("height").and_then(Value::as_f64),
        ) {
            if x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() {
                let x0 = (x as f32).clamp(0.0, 1.0);
                let y0 = (y as f32).clamp(0.0, 1.0);
                let x1 = ((x + w.max(0.01)) as f32).clamp(0.0, 1.0);
                let y1 = ((y + h.max(0.01)) as f32).clamp(0.0, 1.0);
                let (sx0, sy0) = crate::vision::image_coords_to_screen(x0, y0, monitor);
                let (sx1, sy1) = crate::vision::image_coords_to_screen(x1, y1, monitor);
                return Rect {
                    x: sx0,
                    y: sy0,
                    width: (sx1 - sx0).max(16),
                    height: (sy1 - sy0).max(16),
                };
            }
        }
    }

    if let Some(obj) = args.get("bbox").and_then(Value::as_object) {
        if let (Some(x), Some(y), Some(w), Some(h)) = (
            obj.get("x").and_then(Value::as_f64),
            obj.get("y").and_then(Value::as_f64),
            obj.get("width").and_then(Value::as_f64),
            obj.get("height").and_then(Value::as_f64),
        ) {
            if x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() {
                // If all values are in 0.0..=1.0, treat as normalized coordinates.
                if (0.0..=1.0).contains(&x)
                    && (0.0..=1.0).contains(&y)
                    && (0.0..=1.0).contains(&w)
                    && (0.0..=1.0).contains(&h)
                    && (w < 1.0 || h < 1.0)
                {
                    let (sx0, sy0) =
                        crate::vision::image_coords_to_screen(x as f32, y as f32, monitor);
                    let (sx1, sy1) = crate::vision::image_coords_to_screen(
                        (x + w.max(0.01)) as f32,
                        (y + h.max(0.01)) as f32,
                        monitor,
                    );
                    return Rect {
                        x: sx0,
                        y: sy0,
                        width: (sx1 - sx0).max(16),
                        height: (sy1 - sy0).max(16),
                    };
                }

                return Rect {
                    x: x.round() as i32,
                    y: y.round() as i32,
                    width: (w.round() as i32).max(16),
                    height: (h.round() as i32).max(16),
                };
            }
        }
    }

    let width = (monitor.physical_width / 4).max(160) as i32;
    let height = (monitor.physical_height / 6).max(60) as i32;
    Rect {
        x: monitor.origin_x + ((monitor.physical_width as i32 - width) / 2),
        y: monitor.origin_y + ((monitor.physical_height as i32 - height) / 2),
        width,
        height,
    }
}

fn strip_old_screenshots(messages: &[ChatMessage]) -> Vec<ChatMessage> {
    let last_image_idx = messages.iter().rposition(|m| {
        matches!(
            &m.content,
            Some(MessageContent::Parts(parts))
                if parts.iter().any(|p| matches!(p, ContentPart::ImageJpegBase64(_)))
        )
    });

    messages
        .iter()
        .enumerate()
        .map(|(idx, msg)| {
            if Some(idx) == last_image_idx {
                return msg.clone();
            }
            match &msg.content {
                Some(MessageContent::Parts(parts)) => {
                    let cleaned: Vec<ContentPart> = parts
                        .iter()
                        .map(|p| match p {
                            ContentPart::ImageJpegBase64(_) => {
                                ContentPart::Text("[previous screenshot omitted]".into())
                            }
                            other => other.clone(),
                        })
                        .collect();
                    ChatMessage {
                        content: Some(MessageContent::Parts(cleaned)),
                        ..msg.clone()
                    }
                }
                _ => msg.clone(),
            }
        })
        .collect()
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 { u32::from(chunk[1]) } else { 0 };
        let b2 = if chunk.len() > 2 { u32::from(chunk[2]) } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn capture_error_message(lang: Language, _detail: &str) -> String {
    match lang {
        Language::Es => {
            "No pude observar tu pantalla en este momento. Inténtalo de nuevo en un instante."
                .into()
        }
        Language::En => {
            "I couldn't see your screen right now. Please try again in a moment.".into()
        }
    }
}

fn guide_mode_blocked_message(lang: Language) -> String {
    match lang {
        Language::Es => {
            "Estoy en modo Guíame, así que no realizaré clics ni escribiré por ti. Solo te indicaré qué hacer."
                .into()
        }
        Language::En => {
            "I'm in Guide mode, so I won't click or type for you. I will only show you what to do."
                .into()
        }
    }
}

fn elevated_window_message(lang: Language) -> String {
    match lang {
        Language::Es => {
            "Esta ventana se ejecuta como administrador en Windows. Por seguridad, debes hacer clic tú mismo en ella y luego decirme cuando estés listo."
                .into()
        }
        Language::En => {
            "This window is running as administrator in Windows. For safety, please click it manually and let me know when you're ready."
                .into()
        }
    }
}

fn password_blocked_message(lang: Language) -> String {
    match lang {
        Language::Es => {
            "Por tu seguridad, nunca escribo contraseñas. Por favor, escribe tu contraseña tú mismo y avísame cuando termines."
                .into()
        }
        Language::En => {
            "For your safety, I never type passwords. Please type your password yourself and let me know when you're done."
                .into()
        }
    }
}

fn risky_action_summary(lang: Language, element_label: &str) -> String {
    match lang {
        Language::Es => format!("¿Quieres que pulse «{element_label}»?"),
        Language::En => format!("Do you want me to click \"{element_label}\"?"),
    }
}

fn risky_action_reason(lang: Language, _matched_verb: &str) -> String {
    match lang {
        Language::Es => {
            "Esta acción puede enviar información, borrar algo o hacer un cambio importante."
                .into()
        }
        Language::En => {
            "This action may send information, delete something, or make an important change."
                .into()
        }
    }
}

fn step_limit_summary(lang: Language) -> String {
    match lang {
        Language::Es => {
            format!("Ya completé {MAX_AUTONOMOUS_STEPS} pasos seguidos. ¿Quieres que continúe?")
        }
        Language::En => {
            format!("I've completed {MAX_AUTONOMOUS_STEPS} steps in a row. Would you like me to continue?")
        }
    }
}

fn step_limit_reason(lang: Language) -> String {
    match lang {
        Language::Es => {
            "Hago una pausa cada 15 pasos para que siempre mantengas el control.".into()
        }
        Language::En => {
            "I pause every 15 steps so you always stay in control.".into()
        }
    }
}

fn step_limit_paused_message(lang: Language) -> String {
    match lang {
        Language::Es => "Me detuve para que revises cómo va todo. Avísame si quieres seguir.".into(),
        Language::En => {
            "I paused so you can check how things look. Let me know if you want to continue."
                .into()
        }
    }
}

fn cancelled_by_user_message(lang: Language) -> String {
    match lang {
        Language::Es => "De acuerdo, no realicé esa acción.".into(),
        Language::En => "Okay, I didn't perform that action.".into(),
    }
}

fn default_done_message(lang: Language) -> String {
    match lang {
        Language::Es => "Listo.".into(),
        Language::En => "Done.".into(),
    }
}

fn default_confirm_summary(lang: Language) -> String {
    match lang {
        Language::Es => "¿Confirmas que quieres continuar con esta acción?".into(),
        Language::En => "Do you confirm you want to continue with this action?".into(),
    }
}

fn default_confirm_reason(lang: Language) -> String {
    match lang {
        Language::Es => "Prefiero comprobarlo contigo antes de continuar.".into(),
        Language::En => "I'd like to check with you before continuing.".into(),
    }
}

fn repeated_failures_message(lang: Language) -> String {
    match lang {
        Language::Es => {
            "No logré completar ese paso después de varios intentos. Prefiero detenerme para que lo revises y me digas cómo quieres continuar."
                .into()
        }
        Language::En => {
            "I couldn't complete that step after several tries. I'm pausing here so you can take a look and let me know how you'd like to continue."
                .into()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use serde_json::json;

    use super::*;
    use crate::input::{InputAction, InputError};
    use crate::provider::{
        ProviderError, ToolCall, TurnRequest, TurnResponse, UsageSnapshot, VisionModelInfo,
    };
    use crate::vision::{
        CapturedScreen, MonitorGeometry, UiElement, UiSnapshot, VisionError,
    };

    fn test_monitor() -> MonitorGeometry {
        MonitorGeometry {
            origin_x: 0,
            origin_y: 0,
            physical_width: 1280,
            physical_height: 720,
            dpi_scale: 1.0,
        }
    }

    fn test_element(id: usize, name: &str, control_type: &str, is_password: bool) -> UiElement {
        UiElement {
            id,
            name: name.to_string(),
            control_type: control_type.to_string(),
            bbox: Rect {
                x: 100 + (id as i32) * 10,
                y: 200,
                width: 140,
                height: 40,
            },
            is_password,
            is_enabled: true,
        }
    }

    struct MockScreen {
        captures: Mutex<usize>,
    }

    impl MockScreen {
        fn new() -> Self {
            Self {
                captures: Mutex::new(0),
            }
        }

        fn count(&self) -> usize {
            *self.captures.lock().unwrap()
        }
    }

    impl ScreenCapture for MockScreen {
        fn capture_active_monitor(&self) -> Result<CapturedScreen, VisionError> {
            *self.captures.lock().unwrap() += 1;
            // Deliberately minimal bytes: render_set_of_mark will fall back cleanly to raw JPEG.
            Ok(CapturedScreen {
                jpeg_bytes: vec![0xFF, 0xD8, 0xFF, 0xD9],
                image_width: 1280,
                image_height: 720,
                monitor: test_monitor(),
            })
        }
    }

    struct MockUia {
        snapshot: Mutex<UiSnapshot>,
    }

    impl MockUia {
        fn new(snapshot: UiSnapshot) -> Self {
            Self {
                snapshot: Mutex::new(snapshot),
            }
        }
    }

    impl UiAutomationReader for MockUia {
        fn read_foreground_window(
            &self,
            _exclude_pid: u32,
            _monitor: &MonitorGeometry,
        ) -> Result<UiSnapshot, VisionError> {
            Ok(self.snapshot.lock().unwrap().clone())
        }
    }

    struct MockInput {
        executed: Mutex<Vec<InputAction>>,
        on_execute: Mutex<Option<Box<dyn Fn(&InputAction) + Send + Sync>>>,
    }

    impl MockInput {
        fn new() -> Self {
            Self {
                executed: Mutex::new(Vec::new()),
                on_execute: Mutex::new(None),
            }
        }

        fn set_hook(&self, hook: impl Fn(&InputAction) + Send + Sync + 'static) {
            *self.on_execute.lock().unwrap() = Some(Box::new(hook));
        }

        fn executed(&self) -> Vec<InputAction> {
            self.executed.lock().unwrap().clone()
        }
    }

    impl InputController for MockInput {
        fn execute(
            &self,
            action: &InputAction,
            _elements: &[UiElement],
            _monitor: &MonitorGeometry,
            _speed: MouseSpeed,
            abort: &AbortMonitor,
        ) -> Result<(), InputError> {
            if abort.is_aborted() {
                return Err(InputError::Aborted);
            }
            self.executed.lock().unwrap().push(action.clone());
            if let Some(hook) = self.on_execute.lock().unwrap().as_ref() {
                hook(action);
            }
            Ok(())
        }
    }

    struct MockLlm {
        requests: Mutex<Vec<TurnRequest>>,
        responses: Mutex<VecDeque<TurnResponse>>,
        default_response: Mutex<Option<TurnResponse>>,
    }

    impl MockLlm {
        fn with_responses(responses: Vec<TurnResponse>) -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                responses: Mutex::new(responses.into()),
                default_response: Mutex::new(None),
            }
        }

        fn with_default(resp: TurnResponse) -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                responses: Mutex::new(VecDeque::new()),
                default_response: Mutex::new(Some(resp)),
            }
        }

        fn requests(&self) -> Vec<TurnRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl LlmProvider for MockLlm {
        async fn list_vision_models(&self) -> Result<Vec<VisionModelInfo>, ProviderError> {
            Ok(vec![])
        }

        async fn get_usage(&self) -> Result<UsageSnapshot, ProviderError> {
            Err(ProviderError::Unexpected("unused in test".into()))
        }

        async fn complete_turn(&self, req: TurnRequest) -> Result<TurnResponse, ProviderError> {
            self.requests.lock().unwrap().push(req);
            if let Some(next) = self.responses.lock().unwrap().pop_front() {
                return Ok(next);
            }
            if let Some(default) = self.default_response.lock().unwrap().clone() {
                return Ok(default);
            }
            Ok(TurnResponse {
                text: Some("Listo".into()),
                tool_calls: vec![],
            })
        }
    }

    fn event_collector() -> (
        Arc<Mutex<Vec<AgentEvent>>>,
        Arc<dyn Fn(AgentEvent) + Send + Sync>,
    ) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let log_clone = Arc::clone(&log);
        let emit = Arc::new(move |ev: AgentEvent| {
            log_clone.lock().unwrap().push(ev);
        });
        (log, emit)
    }

    async fn wait_for_confirmation(events: &Arc<Mutex<Vec<AgentEvent>>>) {
        for _ in 0..200 {
            if events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, AgentEvent::StateChanged(AgentState::AwaitingConfirmation)))
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("timed out waiting for AwaitingConfirmation state");
    }

    #[tokio::test]
    async fn guide_mode_strips_control_tools_and_emits_highlight() {
        let el = test_element(1, "Configuración", "Button", false);
        let llm = Arc::new(MockLlm::with_responses(vec![
            TurnResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    id: "call_1".into(),
                    name: "highlight_and_explain".into(),
                    arguments: json!({
                        "element_id": 1,
                        "message": "Pulsa aquí para abrir Configuración.",
                        "speech": "Pulsa aquí."
                    }),
                }],
            },
            // Rogue model attempts to click in Guide mode.
            TurnResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    id: "call_2".into(),
                    name: "click".into(),
                    arguments: json!({ "element_id": 1 }),
                }],
            },
        ]));
        let screen = Arc::new(MockScreen::new());
        let uia = Arc::new(MockUia::new(UiSnapshot {
            window_title: "Inicio".into(),
            is_elevated: false,
            elements: vec![el.clone()],
            focused_is_password: false,
        }));
        let input = Arc::new(MockInput::new());
        let abort = Arc::new(AbortMonitor::new());
        let orch = AgentOrchestrator::new(llm.clone(), screen, uia, input.clone(), abort, 999);

        let (events, emit) = event_collector();
        orch.run_turn(
            "¿Dónde está configuración?".into(),
            CompanionMode::Guide,
            Language::Es,
            "deepseek-v4.1-flash".into(),
            MouseSpeed::Normal,
            emit,
        )
        .await;

        let reqs = llm.requests();
        assert_eq!(reqs.len(), 1);
        let tool_names: Vec<&str> = reqs[0].tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            tool_names,
            vec!["highlight_and_explain", "ask_user", "finish"]
        );
        for forbidden in ["click", "type_text", "press_keys", "scroll"] {
            assert!(!tool_names.contains(&forbidden));
        }

        let captured = events.lock().unwrap().clone();
        let expected_monitor = test_monitor();
        assert!(captured.iter().any(|e| matches!(
            e,
            AgentEvent::Highlight { bbox, monitor, message, step_done_button: true }
                if *bbox == el.bbox && *monitor == expected_monitor && message.contains("Configuración")
        )));
        assert!(captured
            .iter()
            .any(|e| matches!(e, AgentEvent::StateChanged(AgentState::Guiding))));
        assert!(input.executed().is_empty());

        // Second turn: rogue model emits `click` in Guide mode -> never executes!
        let (events2, emit2) = event_collector();
        orch.run_turn(
            "Ábrelo".into(),
            CompanionMode::Guide,
            Language::Es,
            "deepseek-v4.1-flash".into(),
            MouseSpeed::Normal,
            emit2,
        )
        .await;

        assert!(input.executed().is_empty());
        let captured2 = events2.lock().unwrap().clone();
        assert!(captured2.iter().any(|e| matches!(e, AgentEvent::Error(_))));
        assert!(captured2
            .iter()
            .any(|e| matches!(e, AgentEvent::StateChanged(AgentState::Idle))));
    }

    #[tokio::test]
    async fn auto_mode_executes_click_then_verifies_and_finishes() {
        let el = test_element(1, "Abrir carpeta", "Button", false);
        let llm = Arc::new(MockLlm::with_responses(vec![
            TurnResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    id: "call_click".into(),
                    name: "click".into(),
                    arguments: json!({ "element_id": 1 }),
                }],
            },
            TurnResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    id: "call_finish".into(),
                    name: "finish".into(),
                    arguments: json!({
                        "message": "Ya abrí la carpeta por ti.",
                        "speech": "Listo."
                    }),
                }],
            },
        ]));
        let screen = Arc::new(MockScreen::new());
        let uia = Arc::new(MockUia::new(UiSnapshot {
            window_title: "Explorador".into(),
            is_elevated: false,
            elements: vec![el],
            focused_is_password: false,
        }));
        let input = Arc::new(MockInput::new());
        let abort = Arc::new(AbortMonitor::new());
        let orch = AgentOrchestrator::new(
            llm.clone(),
            screen.clone(),
            uia,
            input.clone(),
            abort,
            999,
        );

        let (events, emit) = event_collector();
        orch.run_turn(
            "Abre la carpeta".into(),
            CompanionMode::Auto,
            Language::Es,
            "deepseek-v4.1-flash".into(),
            MouseSpeed::Normal,
            emit,
        )
        .await;

        assert_eq!(input.executed().len(), 1);
        assert!(screen.count() >= 2, "expected verify re-capture after click");

        let reqs = llm.requests();
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0].session_id, reqs[1].session_id);

        let captured = events.lock().unwrap().clone();
        let border_on = captured
            .iter()
            .position(|e| matches!(e, AgentEvent::ControlBorder(true)));
        let border_off = captured
            .iter()
            .rposition(|e| matches!(e, AgentEvent::ControlBorder(false)));
        assert!(border_on.is_some());
        assert!(border_off.is_some());
        assert!(border_on.unwrap() < border_off.unwrap());
        assert!(captured.iter().any(|e| matches!(e, AgentEvent::ClearOverlay)));
        assert!(captured.iter().any(|e| matches!(
            e,
            AgentEvent::AssistantMessage { text, .. } if text.contains("carpeta")
        )));
        assert!(captured
            .iter()
            .any(|e| matches!(e, AgentEvent::StateChanged(AgentState::Idle))));
    }

    #[tokio::test]
    async fn safety_guard_intercepts_risky_click_without_llm_confirmation() {
        let el = test_element(1, "Enviar", "Button", false);
        let llm = Arc::new(MockLlm::with_responses(vec![TurnResponse {
            text: None,
            tool_calls: vec![ToolCall {
                id: "call_send".into(),
                name: "click".into(),
                arguments: json!({ "element_id": 1 }),
            }],
        }]));
        let screen = Arc::new(MockScreen::new());
        let uia = Arc::new(MockUia::new(UiSnapshot {
            window_title: "Correo".into(),
            is_elevated: false,
            elements: vec![el],
            focused_is_password: false,
        }));
        let input = Arc::new(MockInput::new());
        let abort = Arc::new(AbortMonitor::new());
        let orch = Arc::new(AgentOrchestrator::new(
            llm,
            screen,
            uia,
            input.clone(),
            abort,
            999,
        ));

        let (events, emit) = event_collector();
        let orch_task = Arc::clone(&orch);
        let handle = tokio::spawn(async move {
            orch_task
                .run_turn(
                    "Envía este correo".into(),
                    CompanionMode::Auto,
                    Language::Es,
                    "deepseek-v4.1-flash".into(),
                    MouseSpeed::Normal,
                    emit,
                )
                .await;
        });

        wait_for_confirmation(&events).await;
        orch.resolve_confirmation(false);
        handle.await.unwrap();

        assert!(input.executed().is_empty());
        let captured = events.lock().unwrap().clone();
        assert!(captured.iter().any(|e| matches!(
            e,
            AgentEvent::ConfirmationRequested { summary, reason, .. }
                if summary.contains("Enviar") && !reason.is_empty()
        )));
        assert!(captured
            .iter()
            .any(|e| matches!(e, AgentEvent::StateChanged(AgentState::Idle))));
    }

    #[tokio::test]
    async fn password_field_blocks_type_text_and_asks_user() {
        let el = test_element(1, "Contraseña", "Edit", true);
        let llm = Arc::new(MockLlm::with_responses(vec![TurnResponse {
            text: None,
            tool_calls: vec![ToolCall {
                id: "call_type".into(),
                name: "type_text".into(),
                arguments: json!({
                    "text": "super-secret",
                    "press_enter": true
                }),
            }],
        }]));
        let screen = Arc::new(MockScreen::new());
        let uia = Arc::new(MockUia::new(UiSnapshot {
            window_title: "Iniciar sesión".into(),
            is_elevated: false,
            elements: vec![el],
            focused_is_password: true,
        }));
        let input = Arc::new(MockInput::new());
        let abort = Arc::new(AbortMonitor::new());
        let orch = AgentOrchestrator::new(llm, screen, uia, input.clone(), abort, 999);

        let (events, emit) = event_collector();
        orch.run_turn(
            "Escribe mi contraseña".into(),
            CompanionMode::Auto,
            Language::Es,
            "deepseek-v4.1-flash".into(),
            MouseSpeed::Normal,
            emit,
        )
        .await;

        assert!(input.executed().is_empty());
        let captured = events.lock().unwrap().clone();
        assert!(captured.iter().any(|e| matches!(
            e,
            AgentEvent::AssistantMessage { text, .. }
                if text.to_lowercase().contains("contraseña")
        )));
        assert!(captured
            .iter()
            .any(|e| matches!(e, AgentEvent::ControlBorder(false))));
        assert!(captured
            .iter()
            .any(|e| matches!(e, AgentEvent::StateChanged(AgentState::Idle))));
    }

    #[tokio::test]
    async fn elevated_uac_window_pauses_and_explains_manual_click() {
        let el = test_element(1, "Aceptar", "Button", false);
        let llm = Arc::new(MockLlm::with_responses(vec![TurnResponse {
            text: None,
            tool_calls: vec![ToolCall {
                id: "call_click".into(),
                name: "click".into(),
                arguments: json!({ "element_id": 1 }),
            }],
        }]));
        let screen = Arc::new(MockScreen::new());
        let uia = Arc::new(MockUia::new(UiSnapshot {
            window_title: "Control de cuentas de usuario".into(),
            is_elevated: true,
            elements: vec![el],
            focused_is_password: false,
        }));
        let input = Arc::new(MockInput::new());
        let abort = Arc::new(AbortMonitor::new());
        let orch = AgentOrchestrator::new(llm, screen, uia, input.clone(), abort, 999);

        let (events, emit) = event_collector();
        orch.run_turn(
            "Pulsa Aceptar".into(),
            CompanionMode::Auto,
            Language::Es,
            "deepseek-v4.1-flash".into(),
            MouseSpeed::Normal,
            emit,
        )
        .await;

        assert!(input.executed().is_empty());
        let captured = events.lock().unwrap().clone();
        assert!(captured.iter().any(|e| matches!(
            e,
            AgentEvent::AssistantMessage { text, .. }
                if text.to_lowercase().contains("administrador")
        )));
        assert!(captured
            .iter()
            .any(|e| matches!(e, AgentEvent::ControlBorder(false))));
        assert!(captured
            .iter()
            .any(|e| matches!(e, AgentEvent::StateChanged(AgentState::Idle))));
    }

    #[tokio::test]
    async fn step_limit_15_stops_and_asks_before_step_16() {
        let el = test_element(1, "Siguiente", "Button", false);
        let llm = Arc::new(MockLlm::with_default(TurnResponse {
            text: None,
            tool_calls: vec![ToolCall {
                id: "call_next".into(),
                name: "click".into(),
                arguments: json!({ "element_id": 1 }),
            }],
        }));
        let screen = Arc::new(MockScreen::new());
        let uia = Arc::new(MockUia::new(UiSnapshot {
            window_title: "Asistente".into(),
            is_elevated: false,
            elements: vec![el],
            focused_is_password: false,
        }));
        let input = Arc::new(MockInput::new());
        let abort = Arc::new(AbortMonitor::new());
        let orch = Arc::new(AgentOrchestrator::new(
            llm,
            screen,
            uia,
            input.clone(),
            abort,
            999,
        ));

        let (events, emit) = event_collector();
        let orch_task = Arc::clone(&orch);
        let handle = tokio::spawn(async move {
            orch_task
                .run_turn(
                    "Avanza en el asistente".into(),
                    CompanionMode::Auto,
                    Language::En,
                    "deepseek-v4.1-flash".into(),
                    MouseSpeed::Normal,
                    emit,
                )
                .await;
        });

        wait_for_confirmation(&events).await;
        assert_eq!(input.executed().len(), MAX_AUTONOMOUS_STEPS);
        orch.resolve_confirmation(false);
        handle.await.unwrap();

        assert_eq!(input.executed().len(), MAX_AUTONOMOUS_STEPS);
        let captured = events.lock().unwrap().clone();
        assert!(captured.iter().any(|e| matches!(
            e,
            AgentEvent::ConfirmationRequested { summary, .. }
                if summary.contains("15")
        )));
    }

    #[tokio::test]
    async fn abort_mid_loop_stops_before_next_input_and_clears_overlay() {
        let el = test_element(1, "Siguiente", "Button", false);
        let llm = Arc::new(MockLlm::with_default(TurnResponse {
            text: None,
            tool_calls: vec![ToolCall {
                id: "call_next".into(),
                name: "click".into(),
                arguments: json!({ "element_id": 1 }),
            }],
        }));
        let screen = Arc::new(MockScreen::new());
        let uia = Arc::new(MockUia::new(UiSnapshot {
            window_title: "Ventana".into(),
            is_elevated: false,
            elements: vec![el],
            focused_is_password: false,
        }));
        let input = Arc::new(MockInput::new());
        let abort = Arc::new(AbortMonitor::new());
        let orch = Arc::new(AgentOrchestrator::new(
            llm,
            screen,
            uia,
            input.clone(),
            abort,
            999,
        ));

        let orch_for_hook = Arc::clone(&orch);
        input.set_hook(move |_| {
            orch_for_hook.abort();
        });

        let (events, emit) = event_collector();
        orch.run_turn(
            "Haz varios clics".into(),
            CompanionMode::Auto,
            Language::Es,
            "deepseek-v4.1-flash".into(),
            MouseSpeed::Normal,
            emit,
        )
        .await;

        assert_eq!(input.executed().len(), 1);
        let captured = events.lock().unwrap().clone();
        assert!(captured
            .iter()
            .any(|e| matches!(e, AgentEvent::ControlBorder(false))));
        assert!(captured.iter().any(|e| matches!(e, AgentEvent::ClearOverlay)));
        assert!(captured
            .iter()
            .any(|e| matches!(e, AgentEvent::StateChanged(AgentState::Aborted))));
    }

    #[tokio::test]
    async fn multi_tool_call_executes_only_first_action_before_recapture() {
        let el1 = test_element(1, "Primero", "Button", false);
        let el2 = test_element(2, "Segundo", "Button", false);
        let llm = Arc::new(MockLlm::with_responses(vec![
            TurnResponse {
                text: None,
                tool_calls: vec![
                    ToolCall {
                        id: "call_1".into(),
                        name: "click".into(),
                        arguments: json!({ "element_id": 1 }),
                    },
                    ToolCall {
                        id: "call_2".into(),
                        name: "click".into(),
                        arguments: json!({ "element_id": 2 }),
                    },
                ],
            },
            TurnResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    id: "call_finish".into(),
                    name: "finish".into(),
                    arguments: json!({ "message": "Listo." }),
                }],
            },
        ]));
        let screen = Arc::new(MockScreen::new());
        let uia = Arc::new(MockUia::new(UiSnapshot {
            window_title: "Ventana".into(),
            is_elevated: false,
            elements: vec![el1, el2],
            focused_is_password: false,
        }));
        let input = Arc::new(MockInput::new());
        let abort = Arc::new(AbortMonitor::new());
        let orch = AgentOrchestrator::new(
            llm.clone(),
            screen.clone(),
            uia,
            input.clone(),
            abort,
            999,
        );

        let (_events, emit) = event_collector();
        orch.run_turn(
            "Pulsa primero y luego revisa".into(),
            CompanionMode::Auto,
            Language::Es,
            "deepseek-v4.1-flash".into(),
            MouseSpeed::Normal,
            emit,
        )
        .await;

        let executed = input.executed();
        assert_eq!(executed.len(), 1);
        assert!(matches!(
            executed[0],
            InputAction::ClickElement { element_id: 1, .. }
        ));
        assert!(screen.count() >= 2, "expected verify re-capture after first action");

        let reqs = llm.requests();
        assert_eq!(reqs.len(), 2);
        let tool_msgs: Vec<&ChatMessage> = reqs[1]
            .messages
            .iter()
            .filter(|m| m.role == "tool")
            .collect();
        assert_eq!(tool_msgs.len(), 2);
        assert_eq!(tool_msgs[0].tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(tool_msgs[1].tool_call_id.as_deref(), Some("call_2"));

        let res1 = match &tool_msgs[0].content {
            Some(MessageContent::Text(s)) => s.as_str(),
            _ => "",
        };
        let res2 = match &tool_msgs[1].content {
            Some(MessageContent::Text(s)) => s.as_str(),
            _ => "",
        };
        assert!(res1.contains("\"ok\":true"));
        assert!(res2.contains("\"ok\":false"));
        assert!(res2.contains("skipped"));
    }

    #[tokio::test]
    async fn repeated_failed_tool_calls_stop_instead_of_looping_forever() {
        let el = test_element(1, "Aceptar", "Button", false);
        let llm = Arc::new(MockLlm::with_default(TurnResponse {
            text: None,
            tool_calls: vec![ToolCall {
                id: "call_unknown".into(),
                name: "nonexistent_tool".into(),
                arguments: json!({}),
            }],
        }));
        let screen = Arc::new(MockScreen::new());
        let uia = Arc::new(MockUia::new(UiSnapshot {
            window_title: "Ventana".into(),
            is_elevated: false,
            elements: vec![el.clone()],
            focused_is_password: false,
        }));
        let input = Arc::new(MockInput::new());
        let abort = Arc::new(AbortMonitor::new());
        let orch = AgentOrchestrator::new(llm.clone(), screen, uia, input.clone(), abort, 999);

        let (events, emit) = event_collector();
        orch.run_turn(
            "Haz algo imposible".into(),
            CompanionMode::Auto,
            Language::Es,
            "deepseek-v4.1-flash".into(),
            MouseSpeed::Normal,
            emit,
        )
        .await;

        assert!(llm.requests().len() <= MAX_CONSECUTIVE_FAILURES);
        assert!(input.executed().is_empty());
        let captured = events.lock().unwrap().clone();
        assert!(captured.iter().any(|e| matches!(
            e,
            AgentEvent::AssistantMessage { text, .. } if !text.trim().is_empty()
        )));
        assert!(captured
            .iter()
            .any(|e| matches!(e, AgentEvent::ControlBorder(false))));
        assert!(captured
            .iter()
            .any(|e| matches!(e, AgentEvent::StateChanged(AgentState::Idle))));

        // Also verify repeated invalid arguments terminate within <= MAX_CONSECUTIVE_FAILURES calls.
        let llm2 = Arc::new(MockLlm::with_default(TurnResponse {
            text: None,
            tool_calls: vec![ToolCall {
                id: "call_bad_args".into(),
                name: "click".into(),
                arguments: json!({}),
            }],
        }));
        let screen2 = Arc::new(MockScreen::new());
        let uia2 = Arc::new(MockUia::new(UiSnapshot {
            window_title: "Window".into(),
            is_elevated: false,
            elements: vec![el],
            focused_is_password: false,
        }));
        let input2 = Arc::new(MockInput::new());
        let abort2 = Arc::new(AbortMonitor::new());
        let orch2 = AgentOrchestrator::new(llm2.clone(), screen2, uia2, input2.clone(), abort2, 999);

        let (events2, emit2) = event_collector();
        orch2
            .run_turn(
                "Click invalid".into(),
                CompanionMode::Auto,
                Language::En,
                "deepseek-v4.1-flash".into(),
                MouseSpeed::Normal,
                emit2,
            )
            .await;

        assert!(llm2.requests().len() <= MAX_CONSECUTIVE_FAILURES);
        assert!(input2.executed().is_empty());
        let captured2 = events2.lock().unwrap().clone();
        assert!(captured2.iter().any(|e| matches!(
            e,
            AgentEvent::AssistantMessage { text, .. } if !text.trim().is_empty()
        )));
        assert!(captured2
            .iter()
            .any(|e| matches!(e, AgentEvent::ControlBorder(false))));
        assert!(captured2
            .iter()
            .any(|e| matches!(e, AgentEvent::StateChanged(AgentState::Idle))));
    }

    #[tokio::test]
    async fn login_window_allows_typing_username_when_password_not_focused() {
        let user_field = test_element(1, "Email", "Edit", false);
        let pass_field = test_element(2, "Contraseña", "Edit", true);
        let llm = Arc::new(MockLlm::with_responses(vec![
            TurnResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    id: "call_type_user".into(),
                    name: "type_text".into(),
                    arguments: json!({
                        "text": "user@example.com",
                        "press_enter": false
                    }),
                }],
            },
            TurnResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    id: "call_finish".into(),
                    name: "finish".into(),
                    arguments: json!({ "message": "Usuario escrito." }),
                }],
            },
        ]));
        let screen = Arc::new(MockScreen::new());
        let uia = Arc::new(MockUia::new(UiSnapshot {
            window_title: "Iniciar sesión".into(),
            is_elevated: false,
            elements: vec![user_field, pass_field],
            focused_is_password: false,
        }));
        let input = Arc::new(MockInput::new());
        let abort = Arc::new(AbortMonitor::new());
        let orch = AgentOrchestrator::new(llm, screen, uia, input.clone(), abort, 999);

        let (_events, emit) = event_collector();
        orch.run_turn(
            "Escribe mi correo".into(),
            CompanionMode::Auto,
            Language::Es,
            "deepseek-v4.1-flash".into(),
            MouseSpeed::Normal,
            emit,
        )
        .await;

        let executed = input.executed();
        assert_eq!(executed.len(), 1);
        assert!(matches!(
            &executed[0],
            InputAction::TypeText { text, press_enter: false } if text == "user@example.com"
        ));
    }

    #[test]
    fn resolve_highlight_bbox_maps_bbox_norm_on_negative_dpi_monitor() {
        let monitor = MonitorGeometry {
            origin_x: -1920,
            origin_y: 0,
            physical_width: 1920,
            physical_height: 1080,
            dpi_scale: 1.0,
        };
        let args = json!({
            "bbox_norm": { "x": 0.5, "y": 0.5, "width": 0.1, "height": 0.1 }
        });
        let rect = resolve_highlight_bbox(&args, &[], &monitor);
        assert_eq!(rect.x, -960);
        assert_eq!(rect.y, 540);
        assert_eq!(rect.width, 192);
        assert_eq!(rect.height, 108);

        // High-DPI primary monitor (2560x1440 at 125%)
        let primary = MonitorGeometry {
            origin_x: 0,
            origin_y: 0,
            physical_width: 2560,
            physical_height: 1440,
            dpi_scale: 1.25,
        };
        let taskbar_args = json!({
            "bbox_norm": { "x": 0.25, "y": 0.95, "width": 0.05, "height": 0.05 }
        });
        let r2 = resolve_highlight_bbox(&taskbar_args, &[], &primary);
        assert_eq!(r2.x, 640);
        assert_eq!(r2.y, 1368);
        assert_eq!(r2.width, 128);
        assert_eq!(r2.height, 72);
    }

    #[test]
    fn strip_old_screenshots_keeps_only_the_latest_image() {
        let messages = vec![
            ChatMessage {
                role: "user".into(),
                content: Some(MessageContent::Parts(vec![
                    ContentPart::Text("step 1".into()),
                    ContentPart::ImageJpegBase64("IMG1".into()),
                ])),
                tool_calls: vec![],
                tool_call_id: None,
            },
            ChatMessage {
                role: "assistant".into(),
                content: Some(MessageContent::Text("ok".into())),
                tool_calls: vec![],
                tool_call_id: None,
            },
            ChatMessage {
                role: "user".into(),
                content: Some(MessageContent::Parts(vec![
                    ContentPart::Text("step 2".into()),
                    ContentPart::ImageJpegBase64("IMG2".into()),
                ])),
                tool_calls: vec![],
                tool_call_id: None,
            },
        ];

        let stripped = strip_old_screenshots(&messages);
        match &stripped[0].content {
            Some(MessageContent::Parts(parts)) => {
                assert!(matches!(&parts[1], ContentPart::Text(t) if t.contains("omitted")));
            }
            _ => panic!("expected parts"),
        }
        match &stripped[2].content {
            Some(MessageContent::Parts(parts)) => {
                assert!(matches!(&parts[1], ContentPart::ImageJpegBase64(d) if d == "IMG2"));
            }
            _ => panic!("expected parts"),
        }
    }

    #[test]
    fn resolve_allowed_app_enforces_strict_allowlist() {
        assert_eq!(
            resolve_allowed_app("Google Chrome"),
            Some(AllowedAppTarget::Executable("chrome.exe"))
        );
        assert_eq!(
            resolve_allowed_app("Configuración"),
            Some(AllowedAppTarget::Uri("ms-settings:"))
        );
        assert_eq!(resolve_allowed_app("powershell"), None);
        assert_eq!(resolve_allowed_app("cmd"), None);
        assert_eq!(resolve_allowed_app("chrome & del *"), None);
    }

    #[tokio::test]
    async fn done_message_skips_second_llm_verification_turn() {
        let el = test_element(1, "Abrir carpeta", "Button", false);
        let llm = Arc::new(MockLlm::with_responses(vec![TurnResponse {
            text: None,
            tool_calls: vec![ToolCall {
                id: "call_click_done".into(),
                name: "click".into(),
                arguments: json!({
                    "element_id": 1,
                    "done_message": "Listo, ya abrí la carpeta."
                }),
            }],
        }]));
        let screen = Arc::new(MockScreen::new());
        let uia = Arc::new(MockUia::new(UiSnapshot {
            window_title: "Explorador".into(),
            is_elevated: false,
            elements: vec![el],
            focused_is_password: false,
        }));
        let input = Arc::new(MockInput::new());
        let abort = Arc::new(AbortMonitor::new());
        let orch = AgentOrchestrator::new(
            llm.clone(),
            screen.clone(),
            uia,
            input.clone(),
            abort,
            999,
        );

        let (events, emit) = event_collector();
        orch.run_turn(
            "Abre la carpeta".into(),
            CompanionMode::Auto,
            Language::Es,
            "deepseek-v4.1-flash".into(),
            MouseSpeed::Normal,
            emit,
        )
        .await;

        assert_eq!(input.executed().len(), 1);
        assert_eq!(llm.requests().len(), 1, "should skip second LLM call");
        assert_eq!(screen.count(), 1, "should skip verification re-capture");
        let captured = events.lock().unwrap().clone();
        assert!(captured.iter().any(|e| matches!(
            e,
            AgentEvent::AssistantMessage { text, .. } if text == "Listo, ya abrí la carpeta."
        )));
    }

    #[tokio::test]
    async fn run_turn_with_options_streams_deltas_chunks_speech_and_honors_cancel() {
        let llm = Arc::new(MockLlm::with_default(TurnResponse {
            text: Some("Hola usuario. Todo está listo.".into()),
            tool_calls: vec![],
        }));
        let screen = Arc::new(MockScreen::new());
        let uia = Arc::new(MockUia::new(UiSnapshot {
            window_title: "Escritorio".into(),
            is_elevated: false,
            elements: vec![],
            focused_is_password: false,
        }));
        let input = Arc::new(MockInput::new());
        let abort = Arc::new(AbortMonitor::new());
        let orch = AgentOrchestrator::new(llm, screen, uia, input, abort, 999);

        let (speech_tx, mut speech_rx) = mpsc::channel(8);
        let metrics = TurnLatencyTracker::new("ptt", "deepseek-v4.1-flash", std::time::Instant::now());
        let (events, emit) = event_collector();

        orch.run_turn_with_options(
            "Hola".into(),
            CompanionMode::Guide,
            Language::Es,
            "deepseek-v4.1-flash".into(),
            MouseSpeed::Normal,
            emit,
            TurnOptions {
                cancel: CancellationToken::new(),
                speech_tx: Some(speech_tx),
                metrics: Some(Arc::clone(&metrics)),
            },
        )
        .await;

        let mut sentences = Vec::new();
        while let Ok(s) = speech_rx.try_recv() {
            sentences.push(s);
        }
        assert_eq!(sentences, vec!["Hola usuario.", "Todo está listo."]);

        let captured = events.lock().unwrap().clone();
        assert!(captured
            .iter()
            .any(|e| matches!(e, AgentEvent::AssistantTextDelta(d) if d.contains("Hola usuario."))));
        assert!(captured.iter().any(|e| matches!(
            e,
            AgentEvent::AssistantMessage { text, speech: None } if text == "Hola usuario. Todo está listo."
        )));
        let snap = metrics.snapshot();
        assert!(snap.context_ms.is_some());
        assert!(snap.llm_ttft_ms.is_some());
        assert!(snap.first_sentence_ms.is_some());
        assert!(snap.llm_total_ms.is_some());
        assert!(!snap.cancelled);

        // Pre-cancelled turn should exit silently without emitting AgentEvent::Error.
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let cancel_metrics =
            TurnLatencyTracker::new("ptt", "deepseek-v4.1-flash", std::time::Instant::now());
        let (cancel_events, cancel_emit) = event_collector();
        orch.run_turn_with_options(
            "Hola".into(),
            CompanionMode::Guide,
            Language::Es,
            "deepseek-v4.1-flash".into(),
            MouseSpeed::Normal,
            cancel_emit,
            TurnOptions {
                cancel: cancelled,
                speech_tx: None,
                metrics: Some(Arc::clone(&cancel_metrics)),
            },
        )
        .await;
        assert!(cancel_metrics.snapshot().cancelled);
        assert!(!cancel_events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, AgentEvent::Error(_))));
    }

    #[tokio::test]
    async fn cached_observation_skips_initial_capture_but_revalidates_password_live() {
        let llm = Arc::new(MockLlm::with_responses(vec![TurnResponse {
            text: None,
            tool_calls: vec![ToolCall {
                id: "tc_1".into(),
                name: "type_text".into(),
                arguments: json!({ "text": "mi-clave" }),
            }],
        }]));
        let screen = Arc::new(MockScreen::new());
        let uia = Arc::new(MockUia::new(UiSnapshot {
            window_title: "Login".into(),
            is_elevated: false,
            elements: vec![],
            focused_is_password: false,
        }));
        let watcher = Arc::new(ScreenContextWatcher::with_window_info_fn(
            screen.clone(),
            uia.clone(),
            999,
            Arc::new(|_| Some((42, "Login".into()))),
        ));
        let cached = PreparedObservation {
            screen: screen.capture_active_monitor().unwrap(),
            snapshot: UiSnapshot {
                window_title: "Login".into(),
                is_elevated: false,
                elements: vec![],
                focused_is_password: false,
            },
            image_base64: "AAAA".into(),
            ui_context: "Window: \"Login\"".into(),
            from_cache: false,
        };
        watcher.update_cache(cached, 42, "Login".into());
        let captures_before_turn = screen.count();

        let input = Arc::new(MockInput::new());
        let abort = Arc::new(AbortMonitor::new());
        let orch = AgentOrchestrator::new(llm, screen.clone(), uia, input.clone(), abort, 999)
            .with_context_watcher(watcher)
            .with_password_check(Arc::new(|_| true));

        let metrics =
            TurnLatencyTracker::new("hands_free", "deepseek-v4.1-flash", std::time::Instant::now());
        let (events, emit) = event_collector();
        orch.run_turn_with_options(
            "Escribe mi clave".into(),
            CompanionMode::Auto,
            Language::Es,
            "deepseek-v4.1-flash".into(),
            MouseSpeed::Normal,
            emit,
            TurnOptions {
                cancel: CancellationToken::new(),
                speech_tx: None,
                metrics: Some(Arc::clone(&metrics)),
            },
        )
        .await;

        assert_eq!(screen.count(), captures_before_turn, "must hit cache without recapturing");
        assert!(metrics.snapshot().cache_hit, "metrics must record cache_hit = true");
        assert!(
            input.executed().is_empty(),
            "live password check must block TypeText even when cached snapshot was safe"
        );
        assert!(events.lock().unwrap().iter().any(|e| matches!(
            e,
            AgentEvent::AssistantMessage { text, .. } if text.contains("contraseña")
        )));
    }

    #[tokio::test]
    async fn open_app_continues_multi_step_when_done_message_is_omitted() {
        let launched = Arc::new(Mutex::new(Vec::<AllowedAppTarget>::new()));
        let launched_ref = Arc::clone(&launched);
        let llm = Arc::new(MockLlm::with_responses(vec![
            TurnResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    id: "tc_open".into(),
                    name: "open_app".into(),
                    arguments: json!({ "app": "chrome" }),
                }],
            },
            TurnResponse {
                text: None,
                tool_calls: vec![ToolCall {
                    id: "tc_finish".into(),
                    name: "finish".into(),
                    arguments: json!({ "message": "Listo, busqué el video en YouTube." }),
                }],
            },
        ]));
        let screen = Arc::new(MockScreen::new());
        let uia = Arc::new(MockUia::new(UiSnapshot {
            window_title: "Chrome".into(),
            is_elevated: false,
            elements: vec![],
            focused_is_password: false,
        }));
        let input = Arc::new(MockInput::new());
        let abort = Arc::new(AbortMonitor::new());
        let orch = AgentOrchestrator::new(llm.clone(), screen.clone(), uia, input, abort, 999)
            .with_app_launcher(Arc::new(move |target| {
                launched_ref.lock().unwrap().push(target);
                Ok(())
            }));

        let (events, emit) = event_collector();
        orch.run_turn(
            "Abrime Chrome y entrá a mi panel interno".into(),
            CompanionMode::Auto,
            Language::Es,
            "deepseek-v4.1-flash".into(),
            MouseSpeed::Normal,
            emit,
        )
        .await;

        assert_eq!(launched.lock().unwrap().len(), 1);
        assert_eq!(llm.requests().len(), 2, "must continue to second LLM turn");
        assert_eq!(screen.count(), 2, "must recapture screen after launching app");
        assert!(events.lock().unwrap().iter().any(|e| matches!(
            e,
            AgentEvent::AssistantMessage { text, .. } if text.contains("YouTube")
        )));
    }

    #[tokio::test]
    async fn auto_mode_suppresses_intermediate_chat_text_deltas_and_speaks_final_reply() {
        let llm = Arc::new(MockLlm::with_responses(vec![
            TurnResponse {
                text: Some("Voy a hacer clic ahora...".into()),
                tool_calls: vec![ToolCall {
                    id: "tc_1".into(),
                    name: "click".into(),
                    arguments: json!({ "x_norm": 0.5, "y_norm": 0.5 }),
                }],
            },
            TurnResponse {
                text: Some("Listo, ya terminé.".into()),
                tool_calls: vec![],
            },
        ]));
        let screen = Arc::new(MockScreen::new());
        let uia = Arc::new(MockUia::new(UiSnapshot {
            window_title: "Chrome".into(),
            is_elevated: false,
            elements: vec![],
            focused_is_password: false,
        }));
        let input = Arc::new(MockInput::new());
        let abort = Arc::new(AbortMonitor::new());
        let orch = AgentOrchestrator::new(llm, screen, uia, input, abort, 999);

        let (speech_tx, mut speech_rx) = mpsc::channel(8);
        let (events, emit) = event_collector();
        orch.run_turn_with_options(
            "Hace clic y termina".into(),
            CompanionMode::Auto,
            Language::Es,
            "deepseek-v4.1-flash".into(),
            MouseSpeed::Normal,
            emit,
            TurnOptions {
                cancel: CancellationToken::new(),
                speech_tx: Some(speech_tx),
                metrics: None,
            },
        )
        .await;

        let captured = events.lock().unwrap().clone();
        assert!(
            !captured
                .iter()
                .any(|e| matches!(e, AgentEvent::AssistantTextDelta(_))),
            "auto mode must not stream intermediate chat text deltas"
        );
        assert!(
            speech_rx.try_recv().is_err(),
            "auto mode must not stream intermediate narration into TTS"
        );
        assert!(captured.iter().any(|e| matches!(
            e,
            AgentEvent::AssistantMessage { text, speech: Some(s) }
                if text == "Listo, ya terminé." && s == "Listo, ya terminé."
        )));
    }
}
