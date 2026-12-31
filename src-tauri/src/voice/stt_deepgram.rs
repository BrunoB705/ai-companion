use std::sync::{Arc, RwLock};
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde::Deserialize;

use crate::storage::Language;

use super::VoiceError;

pub const DEFAULT_DEEPGRAM_BASE_URL: &str = "https://api.deepgram.com";
pub const DEEPGRAM_MODEL: &str = "nova-3";

#[derive(Debug, Deserialize)]
struct DeepgramResponse {
    #[serde(default)]
    results: DeepgramResults,
}

#[derive(Debug, Default, Deserialize)]
struct DeepgramResults {
    #[serde(default)]
    channels: Vec<DeepgramChannel>,
}

#[derive(Debug, Default, Deserialize)]
struct DeepgramChannel {
    #[serde(default)]
    alternatives: Vec<DeepgramAlternative>,
}

#[derive(Debug, Default, Deserialize)]
struct DeepgramAlternative {
    #[serde(default)]
    transcript: String,
}

pub struct DeepgramStt {
    api_key: Arc<RwLock<Option<String>>>,
    base_url: String,
    http: reqwest::Client,
}

impl DeepgramStt {
    pub fn new(initial_api_key: Option<String>) -> Self {
        Self::with_base_url(initial_api_key, DEFAULT_DEEPGRAM_BASE_URL)
    }

    pub fn with_base_url(initial_api_key: Option<String>, base_url: impl Into<String>) -> Self {
        let cleaned = initial_api_key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(15))
            .build()
            .expect("failed to build Deepgram HTTP client");
        Self {
            api_key: Arc::new(RwLock::new(cleaned)),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            http,
        }
    }

    pub fn set_api_key(&self, key: Option<String>) {
        let cleaned = key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        *self.api_key.write().unwrap_or_else(|e| e.into_inner()) = cleaned;
    }

    pub fn has_api_key(&self) -> bool {
        self.api_key
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// Intenta transcribir con Deepgram `nova-3`. Devuelve `None` si no hay clave configurada.
    pub async fn transcribe_if_configured(
        &self,
        wav_bytes: &[u8],
        lang: Language,
    ) -> Option<Result<String, VoiceError>> {
        let key = self
            .api_key
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()?;

        if wav_bytes.len() <= 44 {
            return Some(Ok(String::new()));
        }

        let lang_code = match lang {
            Language::Es => "es",
            Language::En => "en",
        };
        let url = format!(
            "{}/v1/listen?model={}&language={}&smart_format=true&punctuate=true",
            self.base_url, DEEPGRAM_MODEL, lang_code
        );

        let resp = match self
            .http
            .post(&url)
            .header(AUTHORIZATION, format!("Token {key}"))
            .header(CONTENT_TYPE, "audio/wav")
            .body(wav_bytes.to_vec())
            .send()
            .await
        {
            Ok(r) => r,
            Err(err) => return Some(Err(VoiceError::Process(err.to_string()))),
        };

        if !resp.status().is_success() {
            return Some(Err(VoiceError::Process(format!(
                "Deepgram HTTP {}",
                resp.status()
            ))));
        }

        let parsed: DeepgramResponse = match resp.json().await {
            Ok(p) => p,
            Err(err) => return Some(Err(VoiceError::Process(err.to_string()))),
        };

        let transcript = parsed
            .results
            .channels
            .into_iter()
            .next()
            .and_then(|c| c.alternatives.into_iter().next())
            .map(|a| a.transcript.trim().to_string())
            .unwrap_or_default();

        Some(Ok(transcript))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn returns_none_when_key_is_unset_and_transcribes_when_configured() {
        let server = MockServer::start().await;
        let stt = DeepgramStt::with_base_url(None, server.uri());
        assert!(!stt.has_api_key());
        assert!(stt
            .transcribe_if_configured(&vec![0u8; 64], Language::Es)
            .await
            .is_none());

        Mock::given(method("POST"))
            .and(path("/v1/listen"))
            .and(query_param("model", "nova-3"))
            .and(query_param("language", "es"))
            .and(query_param("smart_format", "true"))
            .and(header("authorization", "Token dg-test-key"))
            .and(header("content-type", "audio/wav"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "results": {
                    "channels": [{
                        "alternatives": [{
                            "transcript": "Abrí League of Legends"
                        }]
                    }]
                }
            })))
            .expect(1)
            .mount(&server)
            .await;

        stt.set_api_key(Some("  dg-test-key  ".into()));
        assert!(stt.has_api_key());

        let result = stt
            .transcribe_if_configured(&vec![1u8; 64], Language::Es)
            .await
            .expect("should return Some when configured")
            .expect("should succeed");
        assert_eq!(result, "Abrí League of Legends");
    }

    #[tokio::test]
    async fn surfaces_http_error_for_fallback_handling() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/listen"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;

        let stt = DeepgramStt::with_base_url(Some("bad-key".into()), server.uri());
        let err = stt
            .transcribe_if_configured(&vec![1u8; 64], Language::En)
            .await
            .unwrap()
            .unwrap_err();
        assert!(matches!(err, VoiceError::Process(_)));
    }
}
