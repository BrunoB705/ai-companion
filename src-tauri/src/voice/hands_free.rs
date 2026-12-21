use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::storage::EchoGuardMode;

use super::recorder::{encode_wav_16k_mono, ContinuousAudioStream, VAD_FRAME_SAMPLES};
use super::vad::{SileroVad, SpeechSegmenter, SpeechSegmenterConfig, VadEngine, VadSegmentEvent};
use super::VoiceError;

#[derive(Debug, Clone)]
pub enum HandsFreeEvent {
    SpeechStarted { barge_in: bool },
    UtteranceReady { wav_bytes: Vec<u8>, eot_at: Instant },
    Error(String),
}

#[derive(Debug, Clone)]
pub struct HandsFreeConfig {
    pub silence_end_ms: u32,
    pub barge_in_enabled: bool,
    pub echo_guard_mode: EchoGuardMode,
}

impl Default for HandsFreeConfig {
    fn default() -> Self {
        Self {
            silence_end_ms: 600,
            barge_in_enabled: true,
            echo_guard_mode: EchoGuardMode::Standard,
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

        let worker = thread::Builder::new()
            .name("ai-companion-vad-worker".into())
            .spawn(move || {
                let mut segmenter = SpeechSegmenter::new(segmenter_cfg);
                while !stop_clone.load(Ordering::SeqCst) {
                    let frame = match frame_rx.recv_timeout(Duration::from_millis(50)) {
                        Ok(f) => f,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };

                    let prob = match vad.process_frame(&frame) {
                        Ok(p) => p,
                        Err(err) => {
                            (callbacks.on_event)(HandsFreeEvent::Error(err.to_string()));
                            break;
                        }
                    };

                    let speaking = (callbacks.is_assistant_speaking)();
                    let allow_barge_in = barge_in_enabled && !(callbacks.is_barge_in_blocked)();

                    if let Some(ev) =
                        segmenter.push_frame(&frame, prob, speaking, allow_barge_in)
                    {
                        match ev {
                            VadSegmentEvent::SpeechStart { barge_in } => {
                                (callbacks.on_event)(HandsFreeEvent::SpeechStarted { barge_in });
                            }
                            VadSegmentEvent::SpeechEnd {
                                samples_i16,
                                eot_at,
                            } => {
                                let wav_bytes = encode_wav_16k_mono(&samples_i16);
                                (callbacks.on_event)(HandsFreeEvent::UtteranceReady {
                                    wav_bytes,
                                    eot_at,
                                });
                            }
                        }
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
