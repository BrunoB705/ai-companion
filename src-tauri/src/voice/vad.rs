use std::collections::VecDeque;
use std::time::Instant;

use voice_activity_detector::VoiceActivityDetector;

use crate::storage::EchoGuardMode;

use super::recorder::{f32_to_i16_samples, VAD_FRAME_SAMPLES};
use super::VoiceError;

const FRAME_DURATION_MS: u32 = 32; // 512 muestras / 16 kHz
const TRAILING_PAD_FRAMES: usize = 4; // ~128 ms

pub trait VadEngine: Send {
    fn process_frame(&mut self, frame_512: &[f32; VAD_FRAME_SAMPLES]) -> Result<f32, VoiceError>;
    fn reset(&mut self);
}

pub struct SileroVad {
    detector: VoiceActivityDetector,
}

impl SileroVad {
    pub fn new() -> Result<Self, VoiceError> {
        let detector = VoiceActivityDetector::builder()
            .sample_rate(16_000_i64)
            .chunk_size(VAD_FRAME_SAMPLES)
            .build()
            .map_err(|e| VoiceError::Audio(format!("no se pudo iniciar Silero VAD: {e}")))?;
        Ok(Self { detector })
    }
}

impl VadEngine for SileroVad {
    fn process_frame(&mut self, frame_512: &[f32; VAD_FRAME_SAMPLES]) -> Result<f32, VoiceError> {
        Ok(self.detector.predict(frame_512.iter().copied()))
    }

    fn reset(&mut self) {
        self.detector.reset();
    }
}

#[derive(Debug, Clone)]
pub struct SpeechSegmenterConfig {
    pub speech_start_threshold: f32,
    pub speech_start_frames: usize,
    pub speech_end_threshold: f32,
    pub silence_end_ms: u32,
    pub pre_roll_frames: usize,
    pub min_speech_ms: u32,
    pub max_speech_ms: u32,
    pub echo_guard_mode: EchoGuardMode,
}

impl Default for SpeechSegmenterConfig {
    fn default() -> Self {
        Self {
            speech_start_threshold: 0.55,
            speech_start_frames: 3, // ~96 ms
            speech_end_threshold: 0.22,
            silence_end_ms: 900,
            pre_roll_frames: 10, // ~320 ms
            min_speech_ms: 250,
            max_speech_ms: 25_000,
            echo_guard_mode: EchoGuardMode::Standard,
        }
    }
}

impl SpeechSegmenterConfig {
    fn barge_in_policy(&self) -> (f32, usize, f32) {
        match self.echo_guard_mode {
            EchoGuardMode::Standard => (0.78, 7, 0.025),    // ~224 ms
            EchoGuardMode::SpeakerSafe => (0.88, 10, 0.05), // ~320 ms
        }
    }

    fn silence_end_frames(&self) -> usize {
        self.silence_end_ms.max(FRAME_DURATION_MS).div_ceil(FRAME_DURATION_MS) as usize
    }

    fn min_speech_frames(&self) -> usize {
        self.min_speech_ms.max(FRAME_DURATION_MS).div_ceil(FRAME_DURATION_MS) as usize
    }

    fn max_speech_frames(&self) -> usize {
        self.max_speech_ms.max(1000).div_ceil(FRAME_DURATION_MS) as usize
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VadSegmentEvent {
    SpeechStart {
        barge_in: bool,
    },
    SpeechEnd {
        samples_i16: Vec<i16>,
        eot_at: Instant,
    },
}

pub fn frame_rms(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = frame.iter().map(|&s| s * s).sum();
    (sum_sq / frame.len() as f32).sqrt()
}

pub struct SpeechSegmenter {
    cfg: SpeechSegmenterConfig,
    pre_roll: VecDeque<[f32; VAD_FRAME_SAMPLES]>,
    active_samples: Vec<f32>,
    in_speech: bool,
    consecutive_speech: usize,
    consecutive_silence: usize,
    speech_frames_count: usize,
    total_active_frames: usize,
}

impl SpeechSegmenter {
    pub fn new(cfg: SpeechSegmenterConfig) -> Self {
        let cap = cfg.pre_roll_frames.max(1);
        Self {
            cfg,
            pre_roll: VecDeque::with_capacity(cap),
            active_samples: Vec::new(),
            in_speech: false,
            consecutive_speech: 0,
            consecutive_silence: 0,
            speech_frames_count: 0,
            total_active_frames: 0,
        }
    }

    pub fn is_in_speech(&self) -> bool {
        self.in_speech
    }

    pub fn active_samples_f32(&self) -> &[f32] {
        &self.active_samples
    }

    pub fn reset(&mut self) {
        self.pre_roll.clear();
        self.active_samples.clear();
        self.in_speech = false;
        self.consecutive_speech = 0;
        self.consecutive_silence = 0;
        self.speech_frames_count = 0;
        self.total_active_frames = 0;
    }

    pub fn push_frame(
        &mut self,
        frame: &[f32; VAD_FRAME_SAMPLES],
        prob: f32,
        assistant_speaking: bool,
        allow_barge_in: bool,
    ) -> Option<VadSegmentEvent> {
        if !self.in_speech {
            if self.pre_roll.len() >= self.cfg.pre_roll_frames.max(1) {
                self.pre_roll.pop_front();
            }
            self.pre_roll.push_back(*frame);

            if assistant_speaking && !allow_barge_in {
                self.consecutive_speech = 0;
                return None;
            }

            let (threshold, required_frames, min_rms) = if assistant_speaking {
                self.cfg.barge_in_policy()
            } else {
                (
                    self.cfg.speech_start_threshold,
                    self.cfg.speech_start_frames.max(1),
                    0.0,
                )
            };

            let rms_ok = !assistant_speaking || frame_rms(frame) >= min_rms;
            if prob >= threshold && rms_ok {
                self.consecutive_speech += 1;
                if self.consecutive_speech >= required_frames {
                    self.in_speech = true;
                    self.consecutive_silence = 0;
                    self.speech_frames_count = self.consecutive_speech;
                    self.total_active_frames = self.pre_roll.len();
                    self.active_samples.clear();
                    for prev in &self.pre_roll {
                        self.active_samples.extend_from_slice(prev);
                    }
                    self.pre_roll.clear();
                    self.consecutive_speech = 0;
                    return Some(VadSegmentEvent::SpeechStart {
                        barge_in: assistant_speaking,
                    });
                }
            } else {
                self.consecutive_speech = 0;
            }
            return None;
        }

        // Estamos dentro de un segmento de habla.
        self.active_samples.extend_from_slice(frame);
        self.total_active_frames += 1;

        if prob >= self.cfg.speech_end_threshold {
            self.consecutive_silence = 0;
            self.speech_frames_count += 1;
        } else {
            self.consecutive_silence += 1;
        }

        let silence_limit = self.cfg.silence_end_frames();
        let max_frames = self.cfg.max_speech_frames();
        let should_end =
            self.consecutive_silence >= silence_limit || self.total_active_frames >= max_frames;

        if !should_end {
            return None;
        }

        // Recortar silencios muertos finales dejando un pequeño padding natural.
        let trim_frames = self.consecutive_silence.saturating_sub(TRAILING_PAD_FRAMES);
        let trim_samples = trim_frames * VAD_FRAME_SAMPLES;
        if trim_samples > 0 && trim_samples < self.active_samples.len() {
            let new_len = self.active_samples.len() - trim_samples;
            self.active_samples.truncate(new_len);
        }

        let enough_speech = self.speech_frames_count >= self.cfg.min_speech_frames();
        let raw_samples = std::mem::take(&mut self.active_samples);
        self.in_speech = false;
        self.consecutive_speech = 0;
        self.consecutive_silence = 0;
        self.speech_frames_count = 0;
        self.total_active_frames = 0;

        if !enough_speech {
            return None;
        }

        Some(VadSegmentEvent::SpeechEnd {
            samples_i16: f32_to_i16_samples(&raw_samples),
            eot_at: Instant::now(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loud_frame(amp: f32) -> [f32; VAD_FRAME_SAMPLES] {
        [amp; VAD_FRAME_SAMPLES]
    }

    #[test]
    fn segmenter_includes_pre_roll_and_trims_trailing_silence() {
        let cfg = SpeechSegmenterConfig {
            pre_roll_frames: 4,
            speech_start_frames: 3,
            silence_end_ms: 600, // 19 frames
            min_speech_ms: 250,  // 8 frames
            ..Default::default()
        };
        let mut seg = SpeechSegmenter::new(cfg);

        // 5 frames de silencio inicial (el ring buffer conserva 4).
        for _ in 0..5 {
            assert!(seg.push_frame(&loud_frame(0.0), 0.05, false, true).is_none());
        }

        // 3 frames de voz -> dispara SpeechStart en el tercero.
        assert!(seg.push_frame(&loud_frame(0.2), 0.8, false, true).is_none());
        assert!(seg.push_frame(&loud_frame(0.2), 0.8, false, true).is_none());
        assert_eq!(
            seg.push_frame(&loud_frame(0.2), 0.8, false, true),
            Some(VadSegmentEvent::SpeechStart { barge_in: false })
        );

        // 8 frames más de voz (total > min_speech_ms).
        for _ in 0..8 {
            assert!(seg.push_frame(&loud_frame(0.2), 0.8, false, true).is_none());
        }

        // 19 frames de silencio -> dispara SpeechEnd recortando el silencio sobrante.
        let mut ended = None;
        for _ in 0..19 {
            if let Some(ev) = seg.push_frame(&loud_frame(0.0), 0.05, false, true) {
                ended = Some(ev);
            }
        }

        let Some(VadSegmentEvent::SpeechEnd { samples_i16, .. }) = ended else {
            panic!("se esperaba SpeechEnd");
        };
        // 4 pre-roll + 8 voz + 4 trailing pad = 16 frames * 512 = 8192 muestras
        // (sin los 15 frames extra de silencio muerto).
        assert_eq!(samples_i16.len(), 16 * VAD_FRAME_SAMPLES);
    }

    #[test]
    fn segmenter_discards_short_noise_bursts() {
        let mut seg = SpeechSegmenter::new(SpeechSegmenterConfig::default());
        assert!(seg.push_frame(&loud_frame(0.2), 0.9, false, true).is_none());
        assert!(seg.push_frame(&loud_frame(0.2), 0.9, false, true).is_none());
        assert_eq!(
            seg.push_frame(&loud_frame(0.2), 0.9, false, true),
            Some(VadSegmentEvent::SpeechStart { barge_in: false })
        );
        // Silencio inmediato: solo hubo 3 frames (~96 ms < 250 ms).
        for _ in 0..32 {
            assert!(seg.push_frame(&loud_frame(0.0), 0.05, false, true).is_none());
        }
        assert!(!seg.is_in_speech());
    }

    #[test]
    fn echo_guard_blocks_weak_barge_in_and_allows_strong_sustained_speech() {
        let mut seg = SpeechSegmenter::new(SpeechSegmenterConfig {
            echo_guard_mode: EchoGuardMode::Standard,
            ..Default::default()
        });

        // Baja probabilidad mientras habla el asistente -> ignorado.
        for _ in 0..10 {
            assert!(seg.push_frame(&loud_frame(0.1), 0.70, true, true).is_none());
        }
        // Alta probabilidad pero energía RMS muy baja (eco tenue) -> ignorado.
        for _ in 0..10 {
            assert!(seg.push_frame(&loud_frame(0.005), 0.95, true, true).is_none());
        }
        // Barge-in deshabilitado/bloqueado (ej. AwaitingConfirmation) -> ignorado.
        for _ in 0..10 {
            assert!(seg.push_frame(&loud_frame(0.3), 0.95, true, false).is_none());
        }
        // Habla real sostenida (7 frames, prob >= 0.78, rms >= 0.025) -> barge_in!
        let mut triggered = false;
        for _ in 0..7 {
            if let Some(VadSegmentEvent::SpeechStart { barge_in }) =
                seg.push_frame(&loud_frame(0.2), 0.9, true, true)
            {
                triggered = barge_in;
            }
        }
        assert!(triggered);
    }

    #[test]
    fn silero_vad_smoke_silence_returns_low_probability() {
        let mut vad = SileroVad::new().expect("Silero VAD embebido debe inicializar");
        let prob = vad.process_frame(&[0.0; VAD_FRAME_SAMPLES]).unwrap();
        assert!(prob < 0.5, "se esperaba prob baja en silencio, fue {prob}");
        vad.reset();
    }
}
