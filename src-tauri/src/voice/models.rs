use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use sha2::{Digest, Sha256};

use super::{is_safe_single_name, VoiceError, VoicePackStatus};

const DOWNLOAD_USER_AGENT: &str = "ai-companion-win/0.1.0";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceAssetSpec {
    pub id: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub filename: &'static str,
}

/// Modelo Whisper multilingüe `base` (ggml), fijado a commit y SHA-256 verificados.
pub const WHISPER_BASE_SPEC: VoiceAssetSpec = VoiceAssetSpec {
    id: "whisper-base",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base.bin",
    sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
    filename: "ggml-base.bin",
};

/// Modelo Whisper multilingüe `small-q5_1` (ggml cuantizado), fijado a commit y SHA-256 verificados.
pub const WHISPER_SMALL_Q5_1_SPEC: VoiceAssetSpec = VoiceAssetSpec {
    id: "whisper-small-q5-1",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small-q5_1.bin",
    sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
    filename: "ggml-small-q5_1.bin",
};

/// Voz Piper español de España (`es_ES-davefx-medium.onnx`), fijada a commit y SHA-256 verificados.
pub const PIPER_ES_ES_MODEL: VoiceAssetSpec = VoiceAssetSpec {
    id: "piper-es-es-model",
    url: "https://huggingface.co/rhasspy/piper-voices/resolve/496a42ec36e99a5b544de784a102fbbb35b9967d/es/es_ES/davefx/medium/es_ES-davefx-medium.onnx",
    sha256: "d2c9224e122321aac3c33343957fff4d0f465226cb74c66b0f520ca3f8c0dd07",
    filename: "es_ES-davefx-medium.onnx",
};

/// Configuración JSON de la voz Piper `es_ES-davefx-medium`, fijada a commit y SHA-256 verificados.
pub const PIPER_ES_ES_CONFIG: VoiceAssetSpec = VoiceAssetSpec {
    id: "piper-es-es-config",
    url: "https://huggingface.co/rhasspy/piper-voices/resolve/496a42ec36e99a5b544de784a102fbbb35b9967d/es/es_ES/davefx/medium/es_ES-davefx-medium.onnx.json",
    sha256: "7d82d069eccca0f87963bd23c33166fe1ef6d24a6b231543931bfe692397f256",
    filename: "es_ES-davefx-medium.onnx.json",
};

/// Voz Piper inglés de Estados Unidos (`en_US-lessac-medium.onnx`), fijada a commit y SHA-256 verificados.
pub const PIPER_EN_US_MODEL: VoiceAssetSpec = VoiceAssetSpec {
    id: "piper-en-us-model",
    url: "https://huggingface.co/rhasspy/piper-voices/resolve/496a42ec36e99a5b544de784a102fbbb35b9967d/en/en_US/lessac/medium/en_US-lessac-medium.onnx",
    sha256: "5efe09e69902187827af646e1a6e9d269dee769f9877d17b16b1b46eeaaf019f",
    filename: "en_US-lessac-medium.onnx",
};

/// Configuración JSON de la voz Piper `en_US-lessac-medium`, fijada a commit y SHA-256 verificados.
pub const PIPER_EN_US_CONFIG: VoiceAssetSpec = VoiceAssetSpec {
    id: "piper-en-us-config",
    url: "https://huggingface.co/rhasspy/piper-voices/resolve/496a42ec36e99a5b544de784a102fbbb35b9967d/en/en_US/lessac/medium/en_US-lessac-medium.onnx.json",
    sha256: "efe19c417bed055f2d69908248c6ba650fa135bc868b0e6abb3da181dab690a0",
    filename: "en_US-lessac-medium.onnx.json",
};

/// Voz Piper español de México (`es_MX-ald-medium.onnx`), fijada a commit y SHA-256 verificados.
pub const PIPER_ES_MX_MODEL: VoiceAssetSpec = VoiceAssetSpec {
    id: "piper-es-mx-model",
    url: "https://huggingface.co/rhasspy/piper-voices/resolve/496a42ec36e99a5b544de784a102fbbb35b9967d/es/es_MX/ald/medium/es_MX-ald-medium.onnx",
    sha256: "6ca4b9bc22b3fa19792c212822186fa0f34cb73c1bdced6be83e4038aa946e10",
    filename: "es_MX-ald-medium.onnx",
};

/// Configuración JSON de la voz Piper `es_MX-ald-medium`, fijada a commit y SHA-256 verificados.
pub const PIPER_ES_MX_CONFIG: VoiceAssetSpec = VoiceAssetSpec {
    id: "piper-es-mx-config",
    url: "https://huggingface.co/rhasspy/piper-voices/resolve/496a42ec36e99a5b544de784a102fbbb35b9967d/es/es_MX/ald/medium/es_MX-ald-medium.onnx.json",
    sha256: "94bd0137c7736b2b13ec5c04943e4a0a121b2793ad4bf20c64d625365839edc9",
    filename: "es_MX-ald-medium.onnx.json",
};

/// openWakeWord v0.5.1 — extractor Mel-spectrogram ONNX (~1.06 MB).
pub const OWW_MELSPEC_SPEC: VoiceAssetSpec = VoiceAssetSpec {
    id: "oww-melspectrogram",
    url: "https://github.com/dscripka/openWakeWord/releases/download/v0.5.1/melspectrogram.onnx",
    sha256: "ba2b0e0f8b7b875369a2c89cb13360ff53bac436f2895cced9f479fa65eb176f",
    filename: "melspectrogram.onnx",
};

/// openWakeWord v0.5.1 — modelo de embeddings ONNX (~1.30 MB).
pub const OWW_EMBEDDING_SPEC: VoiceAssetSpec = VoiceAssetSpec {
    id: "oww-embedding",
    url: "https://github.com/dscripka/openWakeWord/releases/download/v0.5.1/embedding_model.onnx",
    sha256: "70d164290c1d095d1d4ee149bc5e00543250a7316b59f31d056cff7bd3075c1f",
    filename: "embedding_model.onnx",
};

/// openWakeWord v0.5.1 — modelo preentrenado por defecto `hey_jarvis_v0.1.onnx` (~1.24 MB).
/// Si el usuario coloca un `hey_companion.onnx` personalizado en `models/wakeword/`, se prioriza automáticamente.
pub const OWW_HEY_JARVIS_SPEC: VoiceAssetSpec = VoiceAssetSpec {
    id: "oww-hey-jarvis",
    url: "https://github.com/dscripka/openWakeWord/releases/download/v0.5.1/hey_jarvis_v0.1.onnx",
    sha256: "94a13cfe60075b132f6a472e7e462e8123ee70861bc3fb58434a73712ee0d2cb",
    filename: "hey_jarvis_v0.1.onnx",
};

pub struct VoiceModelManager {
    models_dir: PathBuf,
}

impl VoiceModelManager {
    pub fn new(models_dir: PathBuf) -> Self {
        Self { models_dir }
    }

    pub fn default_dir() -> PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("ai-companion")
            .join("models")
    }

    pub fn models_dir(&self) -> &Path {
        &self.models_dir
    }

    pub fn wakeword_dir(&self) -> PathBuf {
        self.models_dir.join("wakeword")
    }

    pub fn active_wakeword_model(&self) -> Option<PathBuf> {
        let dir = self.wakeword_dir();
        let custom = dir.join("hey_companion.onnx");
        if custom.is_file() {
            return Some(custom);
        }
        let default_kw = dir.join(OWW_HEY_JARVIS_SPEC.filename);
        if default_kw.is_file() {
            return Some(default_kw);
        }
        None
    }

    pub fn wakeword_ready(&self) -> bool {
        let dir = self.wakeword_dir();
        dir.join(OWW_MELSPEC_SPEC.filename).is_file()
            && dir.join(OWW_EMBEDDING_SPEC.filename).is_file()
            && self.active_wakeword_model().is_some()
    }

    pub fn status(&self) -> VoicePackStatus {
        let has = |name: &str| self.models_dir.join(name).is_file();
        VoicePackStatus {
            whisper_ready: has(WHISPER_SMALL_Q5_1_SPEC.filename)
                || has("ggml-small.bin")
                || has(WHISPER_BASE_SPEC.filename),
            piper_es_ready: has(PIPER_ES_ES_MODEL.filename) && has(PIPER_ES_ES_CONFIG.filename),
            piper_en_ready: has(PIPER_EN_US_MODEL.filename) && has(PIPER_EN_US_CONFIG.filename),
        }
    }

    pub async fn download_asset(
        &self,
        spec: &VoiceAssetSpec,
        on_progress: impl Fn(u64, u64) + Send + Sync,
    ) -> Result<PathBuf, VoiceError> {
        if !is_safe_single_name(spec.filename) {
            return Err(VoiceError::Download(format!(
                "nombre de archivo inválido: {}",
                spec.filename
            )));
        }
        if spec.sha256.len() != 64 || !spec.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(VoiceError::ChecksumMismatch {
                expected: spec.sha256.to_string(),
                actual: String::new(),
            });
        }

        fs::create_dir_all(&self.models_dir)?;
        let final_path = self.models_dir.join(spec.filename);
        let part_path = self.models_dir.join(format!("{}.part", spec.filename));

        let client = reqwest::Client::builder()
            .user_agent(DOWNLOAD_USER_AGENT)
            .connect_timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| VoiceError::Download(e.to_string()))?;

        let response = client
            .get(spec.url)
            .send()
            .await
            .map_err(|e| VoiceError::Download(e.to_string()))?;

        if !response.status().is_success() {
            return Err(VoiceError::Download(format!(
                "respuesta HTTP inesperada: {}",
                response.status()
            )));
        }

        let total = response.content_length().unwrap_or(0);
        let file = File::create(&part_path)?;
        let mut writer = BufWriter::new(file);
        let mut hasher = Sha256::new();
        let mut downloaded: u64 = 0;

        let mut stream = response.bytes_stream();
        while let Some(chunk_result) = stream.next().await {
            let chunk = match chunk_result {
                Ok(bytes) => bytes,
                Err(err) => {
                    drop(writer);
                    let _ = fs::remove_file(&part_path);
                    return Err(VoiceError::Download(err.to_string()));
                }
            };

            if let Err(err) = writer.write_all(&chunk) {
                drop(writer);
                let _ = fs::remove_file(&part_path);
                return Err(VoiceError::Io(err));
            }

            hasher.update(&chunk);
            downloaded += chunk.len() as u64;
            on_progress(downloaded, total);
        }

        let file = match writer.into_inner() {
            Ok(inner) => inner,
            Err(err) => {
                let io_err = err.into_error();
                let _ = fs::remove_file(&part_path);
                return Err(VoiceError::Io(io_err));
            }
        };
        if let Err(err) = file.sync_all() {
            drop(file);
            let _ = fs::remove_file(&part_path);
            return Err(VoiceError::Io(err));
        }
        // Cerrar explícitamente antes de renombrar o eliminar en Windows.
        drop(file);

        let actual = hex::encode(hasher.finalize());
        if !actual.eq_ignore_ascii_case(spec.sha256) {
            let _ = fs::remove_file(&part_path);
            return Err(VoiceError::ChecksumMismatch {
                expected: spec.sha256.to_string(),
                actual,
            });
        }

        if let Err(err) = fs::rename(&part_path, &final_path) {
            let _ = fs::remove_file(&part_path);
            return Err(VoiceError::Io(err));
        }

        Ok(final_path)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::{Arc, Mutex};

    use sha2::{Digest, Sha256};
    use tempfile::TempDir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn sha256_hex(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    #[tokio::test]
    async fn verify_sha256_accepts_valid_and_deletes_corrupt_part_file() {
        let server = MockServer::start().await;
        let payload = b"synthetic-voice-model-bytes-for-testing".to_vec();
        let valid_hash = sha256_hex(&payload).to_uppercase();

        Mock::given(method("GET"))
            .and(path("/valid.bin"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(payload.clone()))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/corrupt.bin"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"corrupted-payload".to_vec()))
            .mount(&server)
            .await;

        let dir = TempDir::new().unwrap();
        let manager = VoiceModelManager::new(dir.path().to_path_buf());

        let valid_url: &'static str = Box::leak(format!("{}/valid.bin", server.uri()).into_boxed_str());
        let valid_hash_static: &'static str = Box::leak(valid_hash.clone().into_boxed_str());
        let valid_spec = VoiceAssetSpec {
            id: "test-valid",
            url: valid_url,
            sha256: valid_hash_static,
            filename: "valid.bin",
        };

        let progress_events = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
        let events_clone = Arc::clone(&progress_events);
        let downloaded_path = manager
            .download_asset(&valid_spec, move |downloaded, total| {
                events_clone.lock().unwrap().push((downloaded, total));
            })
            .await
            .expect("valid download should succeed");

        assert_eq!(downloaded_path, dir.path().join("valid.bin"));
        assert_eq!(fs::read(&downloaded_path).unwrap(), payload);
        assert!(!dir.path().join("valid.bin.part").exists());
        let events = progress_events.lock().unwrap();
        assert!(!events.is_empty());
        assert_eq!(events.last().unwrap().0, payload.len() as u64);

        let corrupt_url: &'static str =
            Box::leak(format!("{}/corrupt.bin", server.uri()).into_boxed_str());
        let corrupt_spec = VoiceAssetSpec {
            id: "test-corrupt",
            url: corrupt_url,
            sha256: valid_hash_static,
            filename: "corrupt.bin",
        };

        let err = manager
            .download_asset(&corrupt_spec, |_, _| {})
            .await
            .expect_err("corrupt download must fail checksum check");

        match err {
            VoiceError::ChecksumMismatch { expected, actual } => {
                assert_eq!(expected.to_ascii_lowercase(), valid_hash.to_ascii_lowercase());
                assert_eq!(actual.to_ascii_lowercase(), sha256_hex(b"corrupted-payload"));
            }
            other => panic!("expected ChecksumMismatch, got {other:?}"),
        }

        assert!(!dir.path().join("corrupt.bin.part").exists());
        assert!(!dir.path().join("corrupt.bin").exists());
    }

    #[test]
    fn voice_pack_status_reflects_present_files() {
        let dir = TempDir::new().unwrap();
        let manager = VoiceModelManager::new(dir.path().to_path_buf());

        assert_eq!(
            manager.status(),
            VoicePackStatus {
                whisper_ready: false,
                piper_es_ready: false,
                piper_en_ready: false,
            }
        );

        fs::write(dir.path().join("ggml-base.bin"), b"w").unwrap();
        fs::write(dir.path().join("es_ES-davefx-medium.onnx"), b"es").unwrap();
        assert_eq!(
            manager.status(),
            VoicePackStatus {
                whisper_ready: true,
                piper_es_ready: false,
                piper_en_ready: false,
            }
        );

        fs::write(dir.path().join("es_ES-davefx-medium.onnx.json"), b"{}").unwrap();
        fs::write(dir.path().join("en_US-lessac-medium.onnx"), b"en").unwrap();
        fs::write(dir.path().join("en_US-lessac-medium.onnx.json"), b"{}").unwrap();
        assert_eq!(
            manager.status(),
            VoicePackStatus {
                whisper_ready: true,
                piper_es_ready: true,
                piper_en_ready: true,
            }
        );
    }

    #[test]
    fn all_builtin_voice_specs_have_pinned_urls_and_valid_sha256() {
        let specs = [
            WHISPER_BASE_SPEC,
            WHISPER_SMALL_Q5_1_SPEC,
            PIPER_ES_ES_MODEL,
            PIPER_ES_ES_CONFIG,
            PIPER_EN_US_MODEL,
            PIPER_EN_US_CONFIG,
            PIPER_ES_MX_MODEL,
            PIPER_ES_MX_CONFIG,
            OWW_MELSPEC_SPEC,
            OWW_EMBEDDING_SPEC,
            OWW_HEY_JARVIS_SPEC,
        ];
        for spec in specs {
            assert!(
                !spec.url.contains("/resolve/main/"),
                "{} must pin a commit revision instead of main",
                spec.id
            );
            assert_eq!(
                spec.sha256.len(),
                64,
                "{} must have a 64-char SHA-256 hex digest",
                spec.id
            );
            assert!(
                spec.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
                "{} SHA-256 must be valid hex",
                spec.id
            );
        }
    }
}
