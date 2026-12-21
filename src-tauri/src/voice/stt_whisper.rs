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
        let model_path = self.models_dir.join(WHISPER_BASE_SPEC.filename);
        if !model_path.is_file() {
            return Err(VoiceError::Io(std::io::Error::new(
                ErrorKind::NotFound,
                format!("modelo Whisper no encontrado: {}", model_path.display()),
            )));
        }

        let lang_code = match lang {
            Language::Es => "es",
            Language::En => "en",
        };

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

            Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
        })
        .await
        .map_err(|e| VoiceError::Process(e.to_string()))?
    }
}
