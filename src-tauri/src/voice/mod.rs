pub mod chunker;
pub mod hands_free;
pub mod metrics;
pub mod models;
pub mod recorder;
pub mod stt_deepgram;
pub mod stt_hybrid;
pub mod stt_whisper;
pub mod tts_piper;
pub mod vad;
pub mod wakeword;

use std::path::{Path, PathBuf};
use std::process::Command;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio_util::sync::CancellationToken;

use crate::storage::Language;

pub use chunker::{clean_for_speech, SentenceChunker};
pub use hands_free::{HandsFreeCallbacks, HandsFreeConfig, HandsFreeController, HandsFreeEvent};
pub use metrics::{
    compute_summary, read_jsonl, LatencyPercentiles, LatencySummary, TurnLatencyRecord,
    TurnLatencyTracker,
};
pub use models::{
    VoiceAssetSpec, VoiceModelManager, OWW_EMBEDDING_SPEC, OWW_HEY_JARVIS_SPEC, OWW_MELSPEC_SPEC,
    PIPER_EN_US_CONFIG, PIPER_EN_US_MODEL, PIPER_ES_ES_CONFIG, PIPER_ES_ES_MODEL,
    WHISPER_BASE_SPEC, WHISPER_SMALL_Q5_1_SPEC,
};
pub use recorder::{
    encode_wav_16k_mono, f32_to_i16_samples, AudioRecorder, ContinuousAudioStream,
    StreamingResampler, VAD_FRAME_SAMPLES,
};
pub use stt_deepgram::{DeepgramStreamSession, DeepgramStt, DEEPGRAM_MODEL};
pub use stt_hybrid::HybridStt;
pub use stt_whisper::WhisperSidecarStt;
pub use tts_piper::PiperSidecarTts;
pub use vad::{SileroVad, SpeechSegmenter, SpeechSegmenterConfig, VadEngine, VadSegmentEvent};
pub use wakeword::{OpenWakeWordDetector, WakeGateState, WakeWordDetector, WakeWordGate};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VoicePackStatus {
    pub whisper_ready: bool,
    pub piper_es_ready: bool,
    pub piper_en_ready: bool,
}

#[derive(Debug, Error)]
pub enum VoiceError {
    #[error("error de descarga: {0}")]
    Download(String),
    #[error("verificación SHA-256 fallida: esperado {expected}, obtenido {actual}")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("error de E/S: {0}")]
    Io(#[from] std::io::Error),
    #[error("error de audio: {0}")]
    Audio(String),
    #[error("binario de voz no encontrado: {0}")]
    SidecarMissing(String),
    #[error("error al ejecutar proceso de voz: {0}")]
    Process(String),
}

#[async_trait]
pub trait SttEngine: Send + Sync {
    async fn transcribe(&self, wav_bytes: Vec<u8>, lang: Language) -> Result<String, VoiceError>;

    /// Devuelve `(backend_activo, modelo_activo)` para diagnóstico.
    fn diagnostics(&self) -> (String, Option<String>) {
        ("cpu".into(), None)
    }
}

#[async_trait]
pub trait TtsEngine: Send + Sync {
    async fn speak(
        &self,
        text: &str,
        voice_id: &str,
        cancel: CancellationToken,
    ) -> Result<(), VoiceError>;

    /// Abre una sesión de síntesis incremental: acepta oraciones por canal
    /// y notifica cuando se reproduce el primer audio y al finalizar la cola.
    async fn speak_stream(
        &self,
        voice_id: &str,
        mut sentences: tokio::sync::mpsc::Receiver<String>,
        cancel: CancellationToken,
        mut on_first_audio: Option<Box<dyn FnOnce() + Send>>,
    ) -> Result<(), VoiceError> {
        while let Some(sentence) = sentences.recv().await {
            if cancel.is_cancelled() {
                return Ok(());
            }
            if sentence.trim().is_empty() {
                continue;
            }
            if let Some(cb) = on_first_audio.take() {
                cb();
            }
            self.speak(&sentence, voice_id, cancel.clone()).await?;
        }
        Ok(())
    }

    /// Precalienta el worker con la voz configurada al iniciar la app o cambiar voz.
    fn warmup(&self, _voice_id: &str) {}

    /// Indica si actualmente se está reproduciendo audio del asistente.
    fn is_speaking(&self) -> bool {
        false
    }
}

/// Busca un ejecutable sidecar en:
/// 1. `explicit` (si se indicó)
/// 2. directorio del ejecutable actual
/// 3. `<exe_dir>/resources/`
/// 4. `<exe_dir>/binaries/`
/// 5. `<cwd>/src-tauri/binaries/` y `<cwd>/binaries/` (solo en compilaciones debug)
/// 6. `%LOCALAPPDATA%/ai-companion/bin/`
pub(crate) fn find_sidecar_binary(
    exe_name: &str,
    explicit: Option<&Path>,
) -> Result<PathBuf, VoiceError> {
    let mut candidates = Vec::new();

    if let Some(path) = explicit {
        candidates.push(path.to_path_buf());
    }

    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_dir) = exe_path.parent() {
            candidates.push(exe_dir.join(exe_name));
            candidates.push(exe_dir.join("resources").join(exe_name));
            candidates.push(exe_dir.join("binaries").join(exe_name));
        }
    }

    #[cfg(debug_assertions)]
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("src-tauri").join("binaries").join(exe_name));
        candidates.push(cwd.join("binaries").join(exe_name));
    }

    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local_app_data)
                .join("ai-companion")
                .join("bin")
                .join(exe_name),
        );
    }

    for candidate in candidates {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    Err(VoiceError::SidecarMissing(exe_name.to_string()))
}

pub(crate) fn is_safe_single_name(name: &str) -> bool {
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains(':')
        || name.contains('\0')
    {
        return false;
    }

    let mut components = Path::new(name).components();
    matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none()
}

pub(crate) fn configure_background_process(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_safe_single_name_rejects_traversal_and_drive_prefixes() {
        for invalid in [
            "",
            ".",
            "..",
            "C:evil",
            "../x",
            "a/b",
            "a\\b",
            "stream:ads",
            "bad\0name",
        ] {
            assert!(
                !is_safe_single_name(invalid),
                "expected {invalid:?} to be rejected"
            );
        }

        for valid in ["es_ES-davefx-medium", "model..v2", "ggml-base.bin"] {
            assert!(
                is_safe_single_name(valid),
                "expected {valid:?} to be accepted"
            );
        }
    }
}
