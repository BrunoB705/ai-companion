use std::sync::{Arc, Mutex};
use std::time::Instant;

use async_trait::async_trait;

use crate::storage::Language;

use super::stt_deepgram::{DeepgramStt, DEEPGRAM_MODEL};
use super::{SttEngine, VoiceError};

/// Motor STT híbrido: usa Deepgram `nova-3` cuando hay una clave configurada
/// y hace fallback automático a Whisper local si no hay clave, no hay red o falla la API.
pub struct HybridStt {
    deepgram: Arc<DeepgramStt>,
    fallback: Arc<dyn SttEngine>,
    last_backend: Mutex<String>,
}

impl HybridStt {
    pub fn new(deepgram: Arc<DeepgramStt>, fallback: Arc<dyn SttEngine>) -> Self {
        let initial = if deepgram.has_api_key() {
            format!("deepgram:{DEEPGRAM_MODEL}")
        } else {
            "local:cpu".into()
        };
        Self {
            deepgram,
            fallback,
            last_backend: Mutex::new(initial),
        }
    }
}

#[async_trait]
impl SttEngine for HybridStt {
    async fn transcribe(&self, wav_bytes: Vec<u8>, lang: Language) -> Result<String, VoiceError> {
        let t0 = Instant::now();
        if let Some(res) = self.deepgram.transcribe_if_configured(&wav_bytes, lang).await {
            match res {
                Ok(text) => {
                    eprintln!(
                        "[perf] stt={}ms mode=deepgram model={}",
                        t0.elapsed().as_millis(),
                        DEEPGRAM_MODEL
                    );
                    if let Ok(mut b) = self.last_backend.lock() {
                        *b = format!("deepgram:{DEEPGRAM_MODEL}");
                    }
                    return Ok(text);
                }
                Err(err) => {
                    eprintln!("[perf] deepgram fallback a whisper local: {err}");
                }
            }
        }

        let res = self.fallback.transcribe(wav_bytes, lang).await;
        if res.is_ok() {
            let (local_backend, _) = self.fallback.diagnostics();
            if let Ok(mut b) = self.last_backend.lock() {
                *b = format!("local:{local_backend}");
            }
        }
        res
    }

    fn diagnostics(&self) -> (String, Option<String>) {
        if self.deepgram.has_api_key() {
            let backend = self
                .last_backend
                .lock()
                .map(|g| g.clone())
                .unwrap_or_else(|_| format!("deepgram:{DEEPGRAM_MODEL}"));
            if backend.starts_with("deepgram:") {
                return (backend, Some(DEEPGRAM_MODEL.to_string()));
            }
        }
        let (local_backend, local_model) = self.fallback.diagnostics();
        (format!("local:{local_backend}"), local_model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    struct CountingLocalStt {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl SttEngine for CountingLocalStt {
        async fn transcribe(&self, _wav: Vec<u8>, _lang: Language) -> Result<String, VoiceError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok("transcripcion local".into())
        }
    }

    #[tokio::test]
    async fn uses_deepgram_when_configured_and_falls_back_to_local_on_error_or_missing_key() {
        let server = MockServer::start().await;
        let local = Arc::new(CountingLocalStt {
            calls: AtomicUsize::new(0),
        });
        let deepgram = Arc::new(DeepgramStt::with_base_url(None, server.uri()));
        let hybrid = HybridStt::new(Arc::clone(&deepgram), Arc::clone(&local) as _);

        // Sin clave -> va directo a local.
        let t0 = hybrid.transcribe(vec![1u8; 64], Language::Es).await.unwrap();
        assert_eq!(t0, "transcripcion local");
        assert_eq!(local.calls.load(Ordering::SeqCst), 1);

        // Con clave válida -> usa Deepgram y no llama a local.
        Mock::given(method("POST"))
            .and(path("/v1/listen"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "results": {
                    "channels": [{
                        "alternatives": [{ "transcript": "hola desde deepgram" }]
                    }]
                }
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        deepgram.set_api_key(Some("dg-valid".into()));
        let t1 = hybrid.transcribe(vec![1u8; 64], Language::Es).await.unwrap();
        assert_eq!(t1, "hola desde deepgram");
        assert_eq!(local.calls.load(Ordering::SeqCst), 1);
        assert_eq!(hybrid.diagnostics().0, "deepgram:nova-3");

        // Error 500 en Deepgram -> fallback automático a local.
        Mock::given(method("POST"))
            .and(path("/v1/listen"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let t2 = hybrid.transcribe(vec![1u8; 64], Language::Es).await.unwrap();
        assert_eq!(t2, "transcripcion local");
        assert_eq!(local.calls.load(Ordering::SeqCst), 2);
    }
}
