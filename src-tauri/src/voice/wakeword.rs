use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, Instant};

use ndarray::{Array2, Array3, Array4};
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::Tensor;

use super::VoiceError;

const OWW_CHUNK_SAMPLES: usize = 1280; // 80 ms a 16 kHz
const MEL_BINS: usize = 32;
const MEL_WINDOW_FRAMES: usize = 76;
const MEL_STRIDE_FRAMES: usize = 8;
const EMBEDDING_DIM: usize = 96;
const EMBEDDING_WINDOW_FRAMES: usize = 16;
const DEFAULT_WAKE_THRESHOLD: f32 = 0.5;
const WAKE_COOLDOWN: Duration = Duration::from_millis(1500);

pub trait WakeWordDetector: Send {
    /// Procesa audio mono 16 kHz `f32` (`-1.0..=1.0`) y devuelve la probabilidad máxima
    /// de palabra clave si se completó al menos un paso de inferencia.
    fn process_16k_frame(&mut self, samples_f32: &[f32]) -> Result<Option<f32>, VoiceError>;
    fn reset(&mut self);
}

/// Detector local openWakeWord (pipeline ONNX de 3 etapas sobre `ort`):
/// `melspectrogram.onnx` -> `embedding_model.onnx` -> `<keyword>.onnx`.
pub struct OpenWakeWordDetector {
    melspec: Session,
    embedding: Session,
    keyword: Session,
    pcm_buf: Vec<f32>,
    mel_frames: VecDeque<[f32; MEL_BINS]>,
    embeddings: VecDeque<[f32; EMBEDDING_DIM]>,
    last_trigger: Option<Instant>,
}

impl OpenWakeWordDetector {
    pub fn load(
        melspec_path: &Path,
        embedding_path: &Path,
        keyword_path: &Path,
    ) -> Result<Self, VoiceError> {
        let build_session = |path: &Path| -> Result<Session, VoiceError> {
            Session::builder()
                .map_err(|e| VoiceError::Audio(format!("ort builder: {e}")))?
                .with_optimization_level(GraphOptimizationLevel::Level3)
                .map_err(|e| VoiceError::Audio(format!("ort opt: {e}")))?
                .with_intra_threads(1)
                .map_err(|e| VoiceError::Audio(format!("ort threads: {e}")))?
                .with_inter_threads(1)
                .map_err(|e| VoiceError::Audio(format!("ort inter: {e}")))?
                .commit_from_file(path)
                .map_err(|e| {
                    VoiceError::Audio(format!("no se pudo cargar modelo ONNX {}: {e}", path.display()))
                })
        };

        let melspec = build_session(melspec_path)?;
        let embedding = build_session(embedding_path)?;
        let keyword = build_session(keyword_path)?;

        let mut embeddings = VecDeque::with_capacity(EMBEDDING_WINDOW_FRAMES + 4);
        for _ in 0..EMBEDDING_WINDOW_FRAMES {
            embeddings.push_back([0.0_f32; EMBEDDING_DIM]);
        }

        Ok(Self {
            melspec,
            embedding,
            keyword,
            pcm_buf: Vec::with_capacity(OWW_CHUNK_SAMPLES * 2),
            mel_frames: VecDeque::with_capacity(MEL_WINDOW_FRAMES + 16),
            embeddings,
            last_trigger: None,
        })
    }

    fn run_chunk(&mut self, chunk: &[f32; OWW_CHUNK_SAMPLES]) -> Result<Option<f32>, VoiceError> {
        // openWakeWord espera valores en rango int16 (-32768..32767) en float32.
        let mut input = Array2::<f32>::zeros((1, OWW_CHUNK_SAMPLES));
        for (i, &s) in chunk.iter().enumerate() {
            input[[0, i]] = (s * 32_767.0).clamp(-32_768.0, 32_767.0);
        }

        let mel_tensor =
            Tensor::from_array(input).map_err(|e| VoiceError::Audio(e.to_string()))?;
        let mel_outputs = self
            .melspec
            .run(ort::inputs![mel_tensor])
            .map_err(|e| VoiceError::Audio(format!("melspec run: {e}")))?;

        let mel_view = mel_outputs[0]
            .try_extract_array::<f32>()
            .map_err(|e| VoiceError::Audio(format!("melspec extract: {e}")))?;
        let flat: Vec<f32> = mel_view.iter().copied().collect();
        for frame in flat.chunks_exact(MEL_BINS) {
            let mut norm = [0.0_f32; MEL_BINS];
            for (idx, &v) in frame.iter().enumerate() {
                norm[idx] = v / 10.0 + 2.0;
            }
            self.mel_frames.push_back(norm);
        }

        let mut max_score: Option<f32> = None;

        while self.mel_frames.len() >= MEL_WINDOW_FRAMES {
            let mut mel_window = Array4::<f32>::zeros((1, MEL_WINDOW_FRAMES, MEL_BINS, 1));
            for t in 0..MEL_WINDOW_FRAMES {
                for b in 0..MEL_BINS {
                    mel_window[[0, t, b, 0]] = self.mel_frames[t][b];
                }
            }
            for _ in 0..MEL_STRIDE_FRAMES {
                self.mel_frames.pop_front();
            }

            let emb_in =
                Tensor::from_array(mel_window).map_err(|e| VoiceError::Audio(e.to_string()))?;
            let emb_out = self
                .embedding
                .run(ort::inputs![emb_in])
                .map_err(|e| VoiceError::Audio(format!("embedding run: {e}")))?;
            let emb_view = emb_out[0]
                .try_extract_array::<f32>()
                .map_err(|e| VoiceError::Audio(format!("embedding extract: {e}")))?;

            let mut emb_vec = [0.0_f32; EMBEDDING_DIM];
            for (i, &v) in emb_view.iter().take(EMBEDDING_DIM).enumerate() {
                emb_vec[i] = v;
            }
            if self.embeddings.len() >= EMBEDDING_WINDOW_FRAMES {
                self.embeddings.pop_front();
            }
            self.embeddings.push_back(emb_vec);

            let mut kw_in = Array3::<f32>::zeros((1, EMBEDDING_WINDOW_FRAMES, EMBEDDING_DIM));
            for t in 0..EMBEDDING_WINDOW_FRAMES {
                for d in 0..EMBEDDING_DIM {
                    kw_in[[0, t, d]] = self.embeddings[t][d];
                }
            }
            let kw_tensor =
                Tensor::from_array(kw_in).map_err(|e| VoiceError::Audio(e.to_string()))?;
            let kw_out = self
                .keyword
                .run(ort::inputs![kw_tensor])
                .map_err(|e| VoiceError::Audio(format!("keyword run: {e}")))?;
            let kw_view = kw_out[0]
                .try_extract_array::<f32>()
                .map_err(|e| VoiceError::Audio(format!("keyword extract: {e}")))?;
            if let Some(&score) = kw_view.iter().next() {
                max_score = Some(max_score.map_or(score, |prev| prev.max(score)));
            }
        }

        if let Some(score) = max_score {
            if score >= DEFAULT_WAKE_THRESHOLD {
                if let Some(prev) = self.last_trigger {
                    if prev.elapsed() < WAKE_COOLDOWN {
                        return Ok(Some(0.0));
                    }
                }
                self.last_trigger = Some(Instant::now());
            }
        }

        Ok(max_score)
    }
}

impl WakeWordDetector for OpenWakeWordDetector {
    fn process_16k_frame(&mut self, samples_f32: &[f32]) -> Result<Option<f32>, VoiceError> {
        self.pcm_buf.extend_from_slice(samples_f32);
        let mut best: Option<f32> = None;

        while self.pcm_buf.len() >= OWW_CHUNK_SAMPLES {
            let mut chunk = [0.0_f32; OWW_CHUNK_SAMPLES];
            chunk.copy_from_slice(&self.pcm_buf[..OWW_CHUNK_SAMPLES]);
            self.pcm_buf.drain(0..OWW_CHUNK_SAMPLES);
            if let Some(score) = self.run_chunk(&chunk)? {
                best = Some(best.map_or(score, |prev| prev.max(score)));
            }
        }

        Ok(best)
    }

    fn reset(&mut self) {
        self.pcm_buf.clear();
        self.mel_frames.clear();
        self.embeddings.clear();
        for _ in 0..EMBEDDING_WINDOW_FRAMES {
            self.embeddings.push_back([0.0_f32; EMBEDDING_DIM]);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeGateState {
    Sleeping,
    JustWoke,
    Awake,
    JustSlept,
}

/// Máquina de estados pura para la ventana activa tras detectar la palabra clave.
pub struct WakeWordGate {
    threshold: f32,
    active_window: Duration,
    awake_until: Option<Instant>,
}

impl WakeWordGate {
    pub fn new(threshold: f32, active_window: Duration) -> Self {
        Self {
            threshold,
            active_window,
            awake_until: None,
        }
    }

    pub fn is_awake(&self, now: Instant) -> bool {
        self.awake_until.is_some_and(|exp| now < exp)
    }

    pub fn notify_activity(&mut self, now: Instant) {
        if self.awake_until.is_some() {
            self.awake_until = Some(now + self.active_window);
        }
    }

    pub fn update(&mut self, now: Instant, wake_score: Option<f32>) -> WakeGateState {
        if let Some(exp) = self.awake_until {
            if now < exp {
                return WakeGateState::Awake;
            }
            self.awake_until = None;
            return WakeGateState::JustSlept;
        }

        if wake_score.is_some_and(|s| s >= self.threshold) {
            self.awake_until = Some(now + self.active_window);
            return WakeGateState::JustWoke;
        }

        WakeGateState::Sleeping
    }

    pub fn force_sleep(&mut self) {
        self.awake_until = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_gate_wakes_on_threshold_extends_on_activity_and_sleeps_on_timeout() {
        let t0 = Instant::now();
        let mut gate = WakeWordGate::new(0.5, Duration::from_secs(20));

        assert_eq!(gate.update(t0, Some(0.2)), WakeGateState::Sleeping);
        assert!(!gate.is_awake(t0));

        assert_eq!(gate.update(t0, Some(0.75)), WakeGateState::JustWoke);
        assert!(gate.is_awake(t0 + Duration::from_secs(10)));

        // Actividad a los 15 s extiende la ventana otros 20 s (hasta t0 + 35 s).
        gate.notify_activity(t0 + Duration::from_secs(15));
        assert_eq!(
            gate.update(t0 + Duration::from_secs(25), None),
            WakeGateState::Awake
        );

        // Pasados los 35 s vuelve a dormir.
        assert_eq!(
            gate.update(t0 + Duration::from_secs(36), None),
            WakeGateState::JustSlept
        );
        assert_eq!(
            gate.update(t0 + Duration::from_secs(37), Some(0.1)),
            WakeGateState::Sleeping
        );
    }
}
