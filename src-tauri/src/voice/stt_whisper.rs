use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::Command;

use async_trait::async_trait;
use uuid::Uuid;

use crate::storage::Language;

use super::models::WHISPER_BASE_SPEC;
use super::{configure_background_process, find_sidecar_binary, SttEngine, VoiceError};

const WHISPER_EXE_NAME: &str = "whisper-cli.exe";
const WHISPER_SMALL_FILENAME: &str = "ggml-small.bin";

const WHISPER_PROMPT_ES: &str = "Abre Google Chrome, Microsoft Edge, Mozilla Firefox, Explorador de archivos, Configuración, Excel, Word, PowerPoint, Outlook, WhatsApp, Spotify, YouTube, Gmail, Bloc de notas, Calculadora.";
const WHISPER_PROMPT_EN: &str = "Open Google Chrome, Microsoft Edge, Mozilla Firefox, File Explorer, Settings, Excel, Word, PowerPoint, Outlook, WhatsApp, Spotify, YouTube, Gmail, Notepad, Calculator.";

fn resolve_whisper_model(models_dir: &std::path::Path) -> Option<PathBuf> {
    let small = models_dir.join(WHISPER_SMALL_FILENAME);
    if small.is_file() {
        return Some(small);
    }
    let base = models_dir.join(WHISPER_BASE_SPEC.filename);
    if base.is_file() {
        return Some(base);
    }
    None
}

fn clean_whisper_transcript(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // Strip common non-speech tokens like [BLANK_AUDIO], [Música], (música), etc.
    let mut out = String::with_capacity(trimmed.len());
    let mut skip_end: Option<char> = None;
    for ch in trimmed.chars() {
        match skip_end {
            Some(end) if ch == end => skip_end = None,
            Some(_) => {}
            None if ch == '[' => skip_end = Some(']'),
            None if ch == '(' => skip_end = Some(')'),
            None => out.push(ch),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct TempWavFile(PathBuf);

impl Drop for TempWavFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub struct WhisperSidecarStt {
    models_dir: PathBuf,
    bin_path: Option<PathBuf>,
}

impl WhisperSidecarStt {
    pub fn new(models_dir: PathBuf, bin_path: Option<PathBuf>) -> Self {
        Self {
            models_dir,
            bin_path,
        }
    }
}

#[async_trait]
impl SttEngine for WhisperSidecarStt {
    async fn transcribe(&self, wav_bytes: Vec<u8>, lang: Language) -> Result<String, VoiceError> {
        let bin_path = find_sidecar_binary(WHISPER_EXE_NAME, self.bin_path.as_deref())?;
        let model_path = resolve_whisper_model(&self.models_dir).ok_or_else(|| {
            VoiceError::Io(std::io::Error::new(
                ErrorKind::NotFound,
                format!(
                    "modelo Whisper no encontrado en: {}",
                    self.models_dir.display()
                ),
            ))
        })?;

        let (lang_code, prompt) = match lang {
            Language::Es => ("es", WHISPER_PROMPT_ES),
            Language::En => ("en", WHISPER_PROMPT_EN),
        };
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().clamp(2, 8))
            .unwrap_or(4);

        tokio::task::spawn_blocking(move || {
            let temp_wav = TempWavFile(
                std::env::temp_dir().join(format!("ai-companion-{}.wav", Uuid::new_v4())),
            );
            fs::write(&temp_wav.0, &wav_bytes)?;

            let mut cmd = Command::new(&bin_path);
            if let Some(dir) = bin_path.parent() {
                cmd.current_dir(dir);
            }
            configure_background_process(&mut cmd);
            cmd.arg("-m")
                .arg(&model_path)
                .arg("-l")
                .arg(lang_code)
                .arg("-t")
                .arg(threads.to_string())
                .arg("--prompt")
                .arg(prompt)
                .arg("--no-timestamps")
                .arg("-f")
                .arg(&temp_wav.0);

            let output = cmd
                .output()
                .map_err(|e| VoiceError::Process(e.to_string()))?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                return Err(VoiceError::Process(if stderr.is_empty() {
                    format!("whisper-cli terminó con estado {}", output.status)
                } else {
                    stderr
                }));
            }

            Ok(clean_whisper_transcript(&String::from_utf8_lossy(
                &output.stdout,
            )))
        })
        .await
        .map_err(|e| VoiceError::Process(e.to_string()))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_whisper_transcript_strips_non_speech_markers() {
        assert_eq!(clean_whisper_transcript("  [BLANK_AUDIO]  "), "");
        assert_eq!(
            clean_whisper_transcript("[Música] Ábreme   Google Chrome (risas)"),
            "Ábreme Google Chrome"
        );
        assert_eq!(
            clean_whisper_transcript("Open Excel please"),
            "Open Excel please"
        );
    }

    #[test]
    fn resolve_whisper_model_prefers_small_over_base() {
        let dir = tempfile::tempdir().unwrap();
        assert!(resolve_whisper_model(dir.path()).is_none());

        fs::write(dir.path().join("ggml-base.bin"), b"base").unwrap();
        assert_eq!(
            resolve_whisper_model(dir.path()).unwrap().file_name().unwrap(),
            "ggml-base.bin"
        );

        fs::write(dir.path().join("ggml-small.bin"), b"small").unwrap();
        assert_eq!(
            resolve_whisper_model(dir.path()).unwrap().file_name().unwrap(),
            "ggml-small.bin"
        );
    }
}
