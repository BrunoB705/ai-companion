use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::storage::EchoGuardMode;

use super::models::{OWW_EMBEDDING_SPEC, OWW_HEY_JARVIS_SPEC, OWW_MELSPEC_SPEC};
use super::recorder::{
    compute_speech_gain, encode_wav_16k_mono, f32_to_i16_with_gain, ContinuousAudioStream,
    VAD_FRAME_SAMPLES,
};
use super::vad::{SileroVad, SpeechSegmenter, SpeechSegmenterConfig, VadEngine, VadSegmentEvent};
use super::wakeword::{OpenWakeWordDetector, WakeGateState, WakeWordDetector, WakeWordGate};
use super::VoiceError;

#[derive(Debug, Clone)]
pub enum HandsFreeEvent {
    WakeWordDetected { score: f32 },
    WakeWindowExpired,
    SpeechStarted { barge_in: bool },
    SpeechAudioChunk(Vec<i16>),
    UtteranceReady { wav_bytes: Vec<u8>, eot_at: Instant },
    Error(String),
}

#[derive(Debug, Clone)]
pub struct HandsFreeConfig {
    pub silence_end_ms: u32,
    pub barge_in_enabled: bool,
    pub echo_guard_mode: EchoGuardMode,
    pub wake_word_enabled: bool,
    pub wake_window_secs: u64,
    pub wakeword_dir: Option<PathBuf>,
}

impl Default for HandsFreeConfig {
    fn default() -> Self {
        Self {
            silence_end_ms: 600,
            barge_in_enabled: true,
            echo_guard_mode: EchoGuardMode::Standard,
            wake_word_enabled: false,
            wake_window_secs: 20,
            wakeword_dir: None,
        }
    }
}

pub struct HandsFreeCallbacks {
    pub is_assistant_speaking: Arc<dyn Fn() -> bool + Send + Sync>,
    pub is_barge_in_blocked: Arc<dyn Fn() -> bool + Send + Sync>,
    pub on_event: Arc<dyn Fn(HandsFreeEvent) + Send + Sync>,
}

struct ActiveSession {
    stop_flag: Arc<AtomicBool>,
    _mic_stream: ContinuousAudioStream,
    worker: Option<JoinHandle<()>>,
}

impl Drop for ActiveSession {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

pub struct HandsFreeController {
    active: Arc<AtomicBool>,
    session: Mutex<Option<ActiveSession>>,
}

impl HandsFreeController {
    pub fn new() -> Self {
        Self {
            active: Arc::new(AtomicBool::new(false)),
            session: Mutex::new(None),
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    pub fn start(
        &self,
        config: HandsFreeConfig,
        callbacks: HandsFreeCallbacks,
    ) -> Result<(), VoiceError> {
        let mut guard = lock_unpoisoned(&self.session);
        if guard.is_some() {
            return Ok(());
        }

        let mut wake_detector: Option<OpenWakeWordDetector> = None;
        if config.wake_word_enabled {
            let dir = config.wakeword_dir.ok_or_else(|| {
                VoiceError::Audio("directorio de modelos wake word no configurado".into())
            })?;
            let melspec = dir.join(OWW_MELSPEC_SPEC.filename);
            let embedding = dir.join(OWW_EMBEDDING_SPEC.filename);
            let custom_kw = dir.join("hey_companion.onnx");
            let keyword = if custom_kw.is_file() {
                custom_kw
            } else {
                dir.join(OWW_HEY_JARVIS_SPEC.filename)
            };
            wake_detector = Some(OpenWakeWordDetector::load(&melspec, &embedding, &keyword)?);
        }

        let mut vad = SileroVad::new()?;
        let (frame_tx, frame_rx) = mpsc::sync_channel::<[f32; VAD_FRAME_SAMPLES]>(64);
        let mic_stream = ContinuousAudioStream::start(frame_tx)?;
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        let active_flag = Arc::clone(&self.active);

        let segmenter_cfg = SpeechSegmenterConfig {
            silence_end_ms: config.silence_end_ms,
            echo_guard_mode: config.echo_guard_mode,
            ..Default::default()
        };
        let barge_in_enabled = config.barge_in_enabled;
        let wake_window = Duration::from_secs(config.wake_window_secs.clamp(5, 120));

        let worker = thread::Builder::new()
            .name("ai-companion-vad-worker".into())
            .spawn(move || {
                let mut segmenter = SpeechSegmenter::new(segmenter_cfg);
                let mut wake_gate = WakeWordGate::new(0.5, wake_window);
                let mut stream_gain: f32 = 1.0;

                while !stop_clone.load(Ordering::SeqCst) {
                    let frame = match frame_rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(f) => f,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if wake_detector.is_some()
                                && wake_gate.update(Instant::now(), None)
                                    == WakeGateState::JustSlept
                            {
                                segmenter.reset();
                                (callbacks.on_event)(HandsFreeEvent::WakeWindowExpired);
                            }
                            continue;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };

                    let now = Instant::now();
                    let speaking = (callbacks.is_assistant_speaking)();

                    // Si el modo palabra clave está activo, filtrar en local con openWakeWord antes de VAD/Deepgram.
                    if let Some(ref mut detector) = wake_detector {
                        if speaking || segmenter.is_in_speech() {
                            wake_gate.notify_activity(now);
                        }
                        let wake_score = if !wake_gate.is_awake(now) {
                            match detector.process_16k_frame(&frame) {
                                Ok(s) => s,
                                Err(err) => {
                                    (callbacks.on_event)(HandsFreeEvent::Error(err.to_string()));
                                    break;
                                }
                            }
                        } else {
                            None
                        };

                        match wake_gate.update(now, wake_score) {
                            WakeGateState::Sleeping => continue,
                            WakeGateState::JustWoke => {
                                segmenter.reset();
                                vad.reset();
                                (callbacks.on_event)(HandsFreeEvent::WakeWordDetected {
                                    score: wake_score.unwrap_or(1.0),
                                });
                                continue;
                            }
                            WakeGateState::JustSlept => {
                                segmenter.reset();
                                (callbacks.on_event)(HandsFreeEvent::WakeWindowExpired);
                                continue;
                            }
                            WakeGateState::Awake => {}
                        }
                    }

                    let prob = match vad.process_frame(&frame) {
                        Ok(p) => p,
                        Err(err) => {
                            (callbacks.on_event)(HandsFreeEvent::Error(err.to_string()));
                            break;
                        }
                    };

                    let allow_barge_in = barge_in_enabled && !(callbacks.is_barge_in_blocked)();
                    let was_in_speech = segmenter.is_in_speech();

                    if let Some(ev) = segmenter.push_frame(&frame, prob, speaking, allow_barge_in) {
                        match ev {
                            VadSegmentEvent::SpeechStart { barge_in } => {
                                wake_gate.notify_activity(now);
                                (callbacks.on_event)(HandsFreeEvent::SpeechStarted { barge_in });
                                let preroll_f32 = segmenter.active_samples_f32();
                                stream_gain = compute_speech_gain(preroll_f32).min(6.0);
                                let preroll = f32_to_i16_with_gain(preroll_f32, stream_gain);
                                if !preroll.is_empty() {
                                    (callbacks.on_event)(HandsFreeEvent::SpeechAudioChunk(preroll));
                                }
                            }
                            VadSegmentEvent::SpeechEnd {
                                samples_i16,
                                eot_at,
                            } => {
                                wake_gate.notify_activity(now);
                                stream_gain = 1.0;
                                let wav_bytes = encode_wav_16k_mono(&samples_i16);
                                (callbacks.on_event)(HandsFreeEvent::UtteranceReady {
                                    wav_bytes,
                                    eot_at,
                                });
                            }
                        }
                    } else if was_in_speech && segmenter.is_in_speech() {
                        (callbacks.on_event)(HandsFreeEvent::SpeechAudioChunk(
                            f32_to_i16_with_gain(&frame, stream_gain),
                        ));
                    }
                }
                active_flag.store(false, Ordering::SeqCst);
            })
            .map_err(|e| VoiceError::Audio(e.to_string()))?;

        self.active.store(true, Ordering::SeqCst);
        *guard = Some(ActiveSession {
            stop_flag,
            _mic_stream: mic_stream,
            worker: Some(worker),
        });
        Ok(())
    }

    pub fn stop(&self) {
        self.active.store(false, Ordering::SeqCst);
        let session = lock_unpoisoned(&self.session).take();
        drop(session);
    }
}

impl Default for HandsFreeController {
    fn default() -> Self {
        Self::new()
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}
