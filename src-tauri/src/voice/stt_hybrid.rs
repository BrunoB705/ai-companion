use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use async_trait::async_trait;

use crate::provider::LlmProvider;
use crate::storage::Language;

use super::{SttEngine, VoiceError};

pub const DEFAULT_CLOUD_STT_MODEL: &str = "mimo-v2.6-flash";

/// Motor STT híbrido: intenta transcribir en OpenCode Go con `mimo-v2.6-flash`
/// y, ante cualquier fallo (sin red, modelo deshabilitado, cuota agotada),
/// hace fallback automático al motor Whisper local.
pub struct HybridStt {
    provider: Arc<RwLock<Option<Arc<dyn LlmProvider>>>>,
    fallback: Arc<dyn SttEngine>,
    cloud_model_id: String,
    last_backend: Mutex<String>,
}

impl HybridStt {
    pub fn new(
        provider: Arc<RwLock<Option<Arc<dyn LlmProvider>>>>,
        fallback: Arc<dyn SttEngine>,
        cloud_model_id: impl Into<String>,
    ) -> Self {
        Self {
            provider,
            fallback,
            cloud_model_id: cloud_model_id.into(),
            last_backend: Mutex::new("cloud-ready".into()),
        }
    }
}

#[async_trait]
impl SttEngine for HybridStt {
    async fn transcribe(&self, wav_bytes: Vec<u8>, lang: Language) -> Result<String, VoiceError> {
        let maybe_provider = self
            .provider
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(Arc::clone);

        if let Some(provider) = maybe_provider {
            let t0 = Instant::now();
            match provider
                .transcribe_audio(&wav_bytes, lang, &self.cloud_model_id)
                .await
            {
                Ok(text) => {
                    eprintln!(
                        "[perf] stt={}ms mode=cloud model={}",
                        t0.elapsed().as_millis(),
                        self.cloud_model_id
                    );
                    if let Ok(mut b) = self.last_backend.lock() {
                        *b = format!("opencode:{}", self.cloud_model_id);
                    }
                    return Ok(text);
                }
                Err(err) => {
                    eprintln!("[perf] cloud stt ({}) fallback a whisper local: {err}", self.cloud_model_id);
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
        let backend = self
            .last_backend
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "cloud-ready".into());
        if backend.starts_with("opencode:") {
            (backend, Some(self.cloud_model_id.clone()))
        } else {
            let (_, local_model) = self.fallback.diagnostics();
            (backend, local_model.or_else(|| Some(self.cloud_model_id.clone())))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{
        ProviderError, TurnRequest, TurnResponse, UsageSnapshot, VisionModelInfo,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct StubProvider {
        result: Result<String, ProviderError>,
    }

    #[async_trait]
    impl LlmProvider for StubProvider {
        async fn list_vision_models(&self) -> Result<Vec<VisionModelInfo>, ProviderError> {
            Ok(vec![])
        }
        async fn get_usage(&self) -> Result<UsageSnapshot, ProviderError> {
            Err(ProviderError::Unexpected("unused".into()))
        }
        async fn complete_turn(&self, _req: TurnRequest) -> Result<TurnResponse, ProviderError> {
            Err(ProviderError::Unexpected("unused".into()))
        }
        async fn transcribe_audio(
            &self,
            _wav_bytes: &[u8],
            _lang: Language,
            _model_id: &str,
        ) -> Result<String, ProviderError> {
            self.result.clone()
        }
    }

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
    async fn uses_cloud_when_available_and_falls_back_to_local_on_error() {
        let local = Arc::new(CountingLocalStt {
            calls: AtomicUsize::new(0),
        });
        let ok_provider: Arc<dyn LlmProvider> = Arc::new(StubProvider {
            result: Ok("hola desde mimo".into()),
        });
        let slot = Arc::new(RwLock::new(Some(ok_provider)));
        let hybrid = HybridStt::new(Arc::clone(&slot), Arc::clone(&local) as _, DEFAULT_CLOUD_STT_MODEL);

        let text = hybrid.transcribe(vec![0u8; 64], Language::Es).await.unwrap();
        assert_eq!(text, "hola desde mimo");
        assert_eq!(local.calls.load(Ordering::SeqCst), 0);
        assert_eq!(hybrid.diagnostics().0, "opencode:mimo-v2.6-flash");

        // Error en nube -> fallback automático a local.
        let err_provider: Arc<dyn LlmProvider> = Arc::new(StubProvider {
            result: Err(ProviderError::Network("offline".into())),
        });
        *slot.write().unwrap() = Some(err_provider);

        let fallback_text = hybrid.transcribe(vec![0u8; 64], Language::Es).await.unwrap();
        assert_eq!(fallback_text, "transcripcion local");
        assert_eq!(local.calls.load(Ordering::SeqCst), 1);
        assert!(hybrid.diagnostics().0.starts_with("local:"));
    }
}
