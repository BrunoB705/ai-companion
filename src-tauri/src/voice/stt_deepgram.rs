use std::sync::{Arc, RwLock};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

use crate::storage::Language;

use super::VoiceError;

pub const DEFAULT_DEEPGRAM_BASE_URL: &str = "https://api.deepgram.com";
pub const DEFAULT_DEEPGRAM_WS_URL: &str = "wss://api.deepgram.com";
pub const DEEPGRAM_MODEL: &str = "nova-3";
const WS_FINALIZE_TIMEOUT: Duration = Duration::from_millis(2500);
const NOVA3_KEYTERMS_QUERY: &str = "&keyterm=Google%20Chrome&keyterm=YouTube&keyterm=League%20of%20Legends&keyterm=Discord&keyterm=Spotify&keyterm=Steam&keyterm=WhatsApp&keyterm=Visual%20Studio%20Code";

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

#[derive(Debug, Deserialize)]
struct DeepgramWsMessage {
    #[serde(rename = "type", default)]
    msg_type: String,
    #[serde(default)]
    is_final: bool,
    #[serde(default)]
    speech_final: bool,
    #[serde(default)]
    channel: DeepgramChannel,
}

/// Sesión de streaming WebSocket hacia Deepgram `nova-3`.
/// Se abre solo cuando el usuario empieza a hablar (cero créditos en silencio)
/// y entrega la transcripción final en ~150-300 ms tras el fin de habla.
pub struct DeepgramStreamSession {
    audio_tx: Option<mpsc::Sender<Vec<u8>>>,
    writer_task: JoinHandle<()>,
    reader_task: JoinHandle<Result<String, VoiceError>>,
}

impl DeepgramStreamSession {
    pub async fn connect(
        api_key: &str,
        lang: Language,
        ws_base_url: &str,
        on_interim: Option<Arc<dyn Fn(String) + Send + Sync>>,
    ) -> Result<Self, VoiceError> {
        // Nova-3 con `es-419` (español latinoamericano) evita confusiones de idioma en comandos cortos.
        let lang_code = match lang {
            Language::Es => "es-419",
            Language::En => "en",
        };
        let url = format!(
            "{}/v1/listen?model={}&language={}&encoding=linear16&sample_rate=16000&channels=1&smart_format=true&punctuate=true&interim_results=true{}",
            ws_base_url.trim_end_matches('/'),
            DEEPGRAM_MODEL,
            lang_code,
            NOVA3_KEYTERMS_QUERY
        );

        let mut req = url
            .into_client_request()
            .map_err(|e| VoiceError::Process(e.to_string()))?;
        let auth_val = HeaderValue::from_str(&format!("Token {api_key}"))
            .map_err(|e| VoiceError::Process(e.to_string()))?;
        req.headers_mut().insert("Authorization", auth_val);

        let (ws_stream, _) = tokio::time::timeout(
            Duration::from_secs(4),
            tokio_tungstenite::connect_async(req),
        )
        .await
        .map_err(|_| VoiceError::Process("timeout conectando WebSocket Deepgram".into()))?
        .map_err(|e| VoiceError::Process(format!("error WebSocket Deepgram: {e}")))?;

        let (mut ws_sink, mut ws_read) = ws_stream.split();
        let (audio_tx, mut audio_rx) = mpsc::channel::<Vec<u8>>(128);

        let writer_task = tokio::spawn(async move {
            while let Some(pcm_bytes) = audio_rx.recv().await {
                if ws_sink.send(Message::Binary(pcm_bytes.into())).await.is_err() {
                    break;
                }
            }
            let _ = ws_sink
                .send(Message::Text(r#"{"type":"Finalize"}"#.into()))
                .await;
            let _ = ws_sink
                .send(Message::Text(r#"{"type":"CloseStream"}"#.into()))
                .await;
            let _ = ws_sink.flush().await;
            // No cerrar el socket de forma prematura: Deepgram cierra la conexión
            // limpiamente después de entregar la última palabra procesada.
        });

        let reader_task = tokio::spawn(async move {
            let mut final_parts: Vec<String> = Vec::new();
            let mut last_interim = String::new();

            while let Some(msg_res) = ws_read.next().await {
                let msg = match msg_res {
                    Ok(m) => m,
                    Err(err) => return Err(VoiceError::Process(err.to_string())),
                };
                match msg {
                    Message::Text(txt) => {
                        let Ok(parsed) = serde_json::from_str::<DeepgramWsMessage>(&txt) else {
                            continue;
                        };
                        if parsed.msg_type == "Results" {
                            let transcript = parsed
                                .channel
                                .alternatives
                                .into_iter()
                                .next()
                                .map(|a| a.transcript.trim().to_string())
                                .unwrap_or_default();
                            if !transcript.is_empty() {
                                if parsed.is_final || parsed.speech_final {
                                    final_parts.push(transcript);
                                    last_interim.clear();
                                } else {
                                    last_interim = transcript.clone();
                                    if let Some(ref cb) = on_interim {
                                        let combined = if final_parts.is_empty() {
                                            transcript
                                        } else {
                                            format!("{} {}", final_parts.join(" "), transcript)
                                        };
                                        cb(combined);
                                    }
                                }
                            }
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }

            if !last_interim.is_empty() {
                final_parts.push(last_interim);
            }
            Ok(final_parts.join(" ").trim().to_string())
        });

        Ok(Self {
            audio_tx: Some(audio_tx),
            writer_task,
            reader_task,
        })
    }

    pub fn try_send_pcm(&self, samples_i16: &[i16]) {
        if samples_i16.is_empty() {
            return;
        }
        if let Some(ref tx) = self.audio_tx {
            let mut bytes = Vec::with_capacity(samples_i16.len() * 2);
            for &s in samples_i16 {
                bytes.extend_from_slice(&s.to_le_bytes());
            }
            let _ = tx.try_send(bytes);
        }
    }

    pub async fn finish(mut self) -> Result<String, VoiceError> {
        drop(self.audio_tx.take());
        let _ = tokio::time::timeout(Duration::from_millis(800), &mut self.writer_task).await;
        match tokio::time::timeout(WS_FINALIZE_TIMEOUT, &mut self.reader_task).await {
            Ok(Ok(res)) => res,
            Ok(Err(join_err)) => Err(VoiceError::Process(join_err.to_string())),
            Err(_) => {
                self.reader_task.abort();
                Err(VoiceError::Process(
                    "timeout esperando transcripción final de Deepgram WS".into(),
                ))
            }
        }
    }
}

pub struct DeepgramStt {
    api_key: Arc<RwLock<Option<String>>>,
    base_url: String,
    ws_base_url: String,
    http: reqwest::Client,
}

impl DeepgramStt {
    pub fn new(initial_api_key: Option<String>) -> Self {
        Self::with_urls(
            initial_api_key,
            DEFAULT_DEEPGRAM_BASE_URL,
            DEFAULT_DEEPGRAM_WS_URL,
        )
    }

    pub fn with_base_url(initial_api_key: Option<String>, base_url: impl Into<String>) -> Self {
        let http_base = base_url.into();
        let ws_base = http_base
            .replacen("https://", "wss://", 1)
            .replacen("http://", "ws://", 1);
        Self::with_urls(initial_api_key, http_base, ws_base)
    }

    pub fn with_urls(
        initial_api_key: Option<String>,
        base_url: impl Into<String>,
        ws_base_url: impl Into<String>,
    ) -> Self {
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
            ws_base_url: ws_base_url.into().trim_end_matches('/').to_string(),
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

    pub async fn start_stream(
        &self,
        lang: Language,
        on_interim: Option<Arc<dyn Fn(String) + Send + Sync>>,
    ) -> Option<Result<DeepgramStreamSession, VoiceError>> {
        let key = self
            .api_key
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()?;
        Some(DeepgramStreamSession::connect(&key, lang, &self.ws_base_url, on_interim).await)
    }

    /// Intenta transcribir con Deepgram `nova-3` vía REST. Devuelve `None` si no hay clave configurada.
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

        // Nova-3 con `es-419` (español latinoamericano) evita confusiones de idioma en comandos cortos.
        let lang_code = match lang {
            Language::Es => "es-419",
            Language::En => "en",
        };
        let url = format!(
            "{}/v1/listen?model={}&language={}&smart_format=true&punctuate=true{}",
            self.base_url, DEEPGRAM_MODEL, lang_code, NOVA3_KEYTERMS_QUERY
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
    use tokio::net::TcpListener;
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
            .and(query_param("language", "es-419"))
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

    #[tokio::test]
    async fn websocket_stream_sends_pcm_and_collects_final_transcript() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let mut saw_binary = false;
            while let Some(Ok(msg)) = ws.next().await {
                match msg {
                    Message::Binary(b) if !b.is_empty() => {
                        saw_binary = true;
                        let interim = json!({
                            "type": "Results",
                            "is_final": false,
                            "channel": { "alternatives": [{ "transcript": "abrí" }] }
                        });
                        ws.send(Message::Text(interim.to_string().into()))
                            .await
                            .unwrap();
                    }
                    Message::Text(t) if t.contains("Finalize") => {
                        let final_msg = json!({
                            "type": "Results",
                            "is_final": true,
                            "speech_final": true,
                            "channel": { "alternatives": [{ "transcript": "Abrí League of Legends" }] }
                        });
                        ws.send(Message::Text(final_msg.to_string().into()))
                            .await
                            .unwrap();
                    }
                    Message::Text(t) if t.contains("CloseStream") => {
                        let _ = ws.close(None).await;
                        break;
                    }
                    _ => {}
                }
            }
            assert!(saw_binary);
        });

        let ws_url = format!("ws://{addr}");
        let interim_seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let interim_clone = Arc::clone(&interim_seen);
        let session = DeepgramStreamSession::connect(
            "dg-key",
            Language::Es,
            &ws_url,
            Some(Arc::new(move |t| {
                interim_clone.lock().unwrap().push(t);
            })),
        )
        .await
        .unwrap();

        session.try_send_pcm(&[100_i16; 512]);
        let transcript = session.finish().await.unwrap();
        server_task.await.unwrap();

        assert_eq!(transcript, "Abrí League of Legends");
        assert!(interim_seen.lock().unwrap().iter().any(|s| s == "abrí"));
    }
}
