use std::fs;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use reqwest::multipart::{Form, Part};
use serde::Deserialize;
use uuid::Uuid;

use crate::storage::Language;

use super::models::{WHISPER_BASE_SPEC, WHISPER_SMALL_Q5_1_SPEC};
use super::{configure_background_process, find_sidecar_binary, SttEngine, VoiceError};

const WHISPER_EXE_NAME: &str = "whisper-cli.exe";
const WHISPER_SERVER_EXE_NAME: &str = "whisper-server.exe";
const WHISPER_TURBO_FILENAME: &str = "ggml-large-v3-turbo-q5_0.bin";
const WHISPER_SMALL_FILENAME: &str = "ggml-small.bin";
const SERVER_STARTUP_TIMEOUT: Duration = Duration::from_secs(20);

const WHISPER_PROMPT_ES: &str = "Abrime Google Chrome, Microsoft Edge, Firefox, Explorador de archivos, Configuración, Excel, Word, PowerPoint, Outlook, WhatsApp, Spotify, YouTube, Gmail, Bloc de notas, Calculadora. Señalame dónde está el botón.";
const WHISPER_PROMPT_EN: &str = "Open Google Chrome, Microsoft Edge, Firefox, File Explorer, Settings, Excel, Word, PowerPoint, Outlook, WhatsApp, Spotify, YouTube, Gmail, Notepad, Calculator. Show me where the button is.";

fn resolve_whisper_model(models_dir: &std::path::Path) -> Option<PathBuf> {
    // Preferir `small-q5_1` (~190 MB, más rápido en CPU/GPU), luego `small`, `base`
    // y por último `large-v3-turbo-q5_0` como respaldo.
    for filename in [
        WHISPER_SMALL_Q5_1_SPEC.filename,
        WHISPER_SMALL_FILENAME,
        WHISPER_BASE_SPEC.filename,
        WHISPER_TURBO_FILENAME,
    ] {
        let path = models_dir.join(filename);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

fn has_vulkan_backend_next_to(server_exe: &Path) -> bool {
    server_exe
        .parent()
        .map(|dir| dir.join("ggml-vulkan.dll").is_file())
        .unwrap_or(false)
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

struct WarmWhisperServer {
    child: Child,
    port: u16,
    model_path: PathBuf,
}

impl Drop for WarmWhisperServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Deserialize)]
struct ServerInferenceResponse {
    #[serde(default)]
    text: String,
}

pub struct WhisperSidecarStt {
    models_dir: PathBuf,
    bin_path: Option<PathBuf>,
    server: Mutex<Option<WarmWhisperServer>>,
    active_backend: Mutex<String>,
    active_model: Mutex<Option<String>>,
    http: reqwest::Client,
}

impl WhisperSidecarStt {
    pub fn new(models_dir: PathBuf, bin_path: Option<PathBuf>) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(30))
            .build()
            .expect("failed to build whisper HTTP client");
        Self {
            models_dir,
            bin_path,
            server: Mutex::new(None),
            active_backend: Mutex::new("cpu".into()),
            active_model: Mutex::new(None),
            http,
        }
    }

    pub fn detect_vulkan_backend(&self) -> bool {
        find_sidecar_binary(WHISPER_SERVER_EXE_NAME, None)
            .map(|exe| has_vulkan_backend_next_to(&exe))
            .unwrap_or(false)
    }

    fn spawn_server_attempt(
        server_exe: &Path,
        model_path: &Path,
        threads: usize,
        port: u16,
        use_gpu: bool,
    ) -> Option<Child> {
        let mut cmd = Command::new(server_exe);
        if let Some(dir) = server_exe.parent() {
            cmd.current_dir(dir);
        }
        configure_background_process(&mut cmd);
        cmd.arg("-m")
            .arg(model_path)
            .arg("-t")
            .arg(threads.to_string())
            .arg("--host")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(port.to_string())
            .arg("--inference-path")
            .arg("/inference")
            .arg("-fa")
            .arg("-nt")
            .arg("-sns")
            .arg("-bs")
            .arg("1")
            .arg("-bo")
            .arg("1");
        if !use_gpu {
            cmd.arg("-ng");
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd.spawn().ok()
    }

    fn wait_for_server(guard: &mut Option<WarmWhisperServer>, port: u16) -> bool {
        let started = Instant::now();
        while started.elapsed() < SERVER_STARTUP_TIMEOUT {
            if std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
                Duration::from_millis(120),
            )
            .is_ok()
            {
                return true;
            }
            if let Some(ref mut srv) = *guard {
                if !matches!(srv.child.try_wait(), Ok(None)) {
                    *guard = None;
                    return false;
                }
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        *guard = None;
        false
    }

    fn ensure_server_port(&self, model_path: &Path, threads: usize) -> Option<u16> {
        let mut guard = self.server.lock().ok()?;
        if let Some(ref mut srv) = *guard {
            if srv.model_path == model_path && matches!(srv.child.try_wait(), Ok(None)) {
                return Some(srv.port);
            }
            *guard = None;
        }

        let server_exe = find_sidecar_binary(WHISPER_SERVER_EXE_NAME, None).ok()?;
        let vulkan_available = has_vulkan_backend_next_to(&server_exe);
        let attempts: &[bool] = if vulkan_available {
            &[true, false]
        } else {
            &[false]
        };

        for &use_gpu in attempts {
            let port = pick_free_loopback_port()?;
            let Some(child) =
                Self::spawn_server_attempt(&server_exe, model_path, threads, port, use_gpu)
            else {
                continue;
            };
            *guard = Some(WarmWhisperServer {
                child,
                port,
                model_path: model_path.to_path_buf(),
            });
            if Self::wait_for_server(&mut guard, port) {
                let backend = if use_gpu { "vulkan" } else { "cpu" };
                if let Ok(mut b) = self.active_backend.lock() {
                    *b = backend.to_string();
                }
                if let Ok(mut m) = self.active_model.lock() {
                    *m = model_path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string());
                }
                eprintln!(
                    "[perf] whisper-server listo backend={backend} model={}",
                    model_path.display()
                );
                return Some(port);
            }
            if use_gpu {
                eprintln!("[perf] whisper-server Vulkan falló al iniciar; fallback a CPU");
            }
        }

        None
    }

    async fn transcribe_via_server(
        &self,
        port: u16,
        wav_bytes: &[u8],
        lang_code: &str,
        prompt: &str,
    ) -> Result<String, VoiceError> {
        let part = Part::bytes(wav_bytes.to_vec())
            .file_name("audio.wav")
            .mime_str("audio/wav")
            .map_err(|e| VoiceError::Process(e.to_string()))?;
        let form = Form::new()
            .part("file", part)
            .text("language", lang_code.to_string())
            .text("prompt", prompt.to_string())
            .text("temperature", "0.0")
            .text("response_format", "json");

        let url = format!("http://127.0.0.1:{port}/inference");
        let resp = self
            .http
            .post(url)
            .multipart(form)
            .send()
            .await
            .map_err(|e| VoiceError::Process(e.to_string()))?;

        if !resp.status().is_success() {
            return Err(VoiceError::Process(format!(
                "whisper-server HTTP {}",
                resp.status()
            )));
        }

        let body: ServerInferenceResponse = resp
            .json()
            .await
            .map_err(|e| VoiceError::Process(e.to_string()))?;
        Ok(clean_whisper_transcript(&body.text))
    }
}

fn pick_free_loopback_port() -> Option<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
    Some(listener.local_addr().ok()?.port())
}

#[async_trait]
impl SttEngine for WhisperSidecarStt {
    async fn transcribe(&self, wav_bytes: Vec<u8>, lang: Language) -> Result<String, VoiceError> {
        let stt_start = Instant::now();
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
            .map(|n| (n.get() / 2).clamp(2, 6))
            .unwrap_or(4);

        // Fast path: keep whisper-server.exe warm in memory to avoid reloading model weights on every turn.
        if let Some(port) = self.ensure_server_port(&model_path, threads) {
            match self
                .transcribe_via_server(port, &wav_bytes, lang_code, prompt)
                .await
            {
                Ok(text) => {
                    eprintln!("[perf] stt={}ms mode=server", stt_start.elapsed().as_millis());
                    return Ok(text);
                }
                Err(err) => {
                    eprintln!("[perf] whisper-server fallback to cli: {err}");
                }
            }
        }

        // Fallback path: one-shot whisper-cli.exe subprocess.
        let bin_path = find_sidecar_binary(WHISPER_EXE_NAME, self.bin_path.as_deref())?;
        let text = tokio::task::spawn_blocking(move || {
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
        .map_err(|e| VoiceError::Process(e.to_string()))??;

        eprintln!("[perf] stt={}ms mode=cli", stt_start.elapsed().as_millis());
        Ok(text)
    }

    fn diagnostics(&self) -> (String, Option<String>) {
        let backend = self
            .active_backend
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "cpu".into());
        let model = self
            .active_model
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .or_else(|| {
                resolve_whisper_model(&self.models_dir)
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            });
        (backend, model)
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
    fn resolve_whisper_model_prefers_small_q5_1_over_small_and_base() {
        let dir = tempfile::tempdir().unwrap();
        assert!(resolve_whisper_model(dir.path()).is_none());

        fs::write(dir.path().join("ggml-large-v3-turbo-q5_0.bin"), b"turbo").unwrap();
        assert_eq!(
            resolve_whisper_model(dir.path()).unwrap().file_name().unwrap(),
            "ggml-large-v3-turbo-q5_0.bin"
        );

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

        fs::write(dir.path().join("ggml-small-q5_1.bin"), b"q5_1").unwrap();
        assert_eq!(
            resolve_whisper_model(dir.path()).unwrap().file_name().unwrap(),
            "ggml-small-q5_1.bin"
        );
    }

    #[test]
    fn detects_vulkan_backend_next_to_server_binary() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("whisper-server.exe");
        fs::write(&exe, b"bin").unwrap();
        assert!(!has_vulkan_backend_next_to(&exe));

        fs::write(dir.path().join("ggml-vulkan.dll"), b"vk").unwrap();
        assert!(has_vulkan_backend_next_to(&exe));
    }
}
