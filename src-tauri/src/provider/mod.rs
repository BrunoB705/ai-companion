pub mod opencode_go;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::storage::Language;

const PREFERRED_DEFAULT_MODELS: [&str; 3] = [
    "deepseek-v4.1-flash",
    "kimi-k3.1-pro",
    "glm-5.3-flash",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VisionModelInfo {
    pub id: String,
    pub name: String,
    pub zdr: bool,
    pub monthly_go_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageMeter {
    pub status: String,
    pub percent: u8,
    pub resets_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSnapshot {
    pub rolling: UsageMeter,
    pub weekly: UsageMeter,
    pub monthly: UsageMeter,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MessageContent {
    Text(String),
    Parts(Vec<ContentPart>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ContentPart {
    Text(String),
    ImageJpegBase64(String),
    AudioWavBase64(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: Option<MessageContent>,
    pub tool_calls: Vec<ToolCall>,
    pub tool_call_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TurnRequest {
    pub model_id: String,
    pub session_id: String,
    pub system_prompt: String,
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolDefinition>,
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TurnResponse {
    pub text: Option<String>,
    pub tool_calls: Vec<ToolCall>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    TextDelta(String),
    ToolCallStarted {
        index: usize,
        id: String,
        name: String,
    },
    Completed(TurnResponse),
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProviderError {
    #[error("cancelled")]
    Cancelled,
    #[error("invalid api key")]
    InvalidApiKey,
    #[error("subscription required")]
    SubscriptionRequired,
    #[error("rate limited")]
    RateLimited { resets_at: Option<String> },
    #[error("network error: {0}")]
    Network(String),
    #[error("unexpected error: {0}")]
    Unexpected(String),
}

impl ProviderError {
    pub fn user_message(&self, lang: Language) -> String {
        match (self, lang) {
            (Self::Cancelled, _) => String::new(),
            (Self::InvalidApiKey, Language::Es) => {
                "Tu clave de API no parece válida. Revísala en la configuración e inténtalo de nuevo."
                    .into()
            }
            (Self::InvalidApiKey, Language::En) => {
                "Your API key doesn't look valid. Please check it in settings and try again."
                    .into()
            }
            (Self::SubscriptionRequired, Language::Es) => {
                "Tu cuenta necesita una suscripción activa de OpenCode Go para usar este asistente."
                    .into()
            }
            (Self::SubscriptionRequired, Language::En) => {
                "Your account needs an active OpenCode Go subscription to use this assistant."
                    .into()
            }
            (Self::RateLimited { resets_at: Some(ts) }, Language::Es) => format!(
                "Alcanzaste el límite de uso por ahora. Podrás volver a intentarlo a partir de {ts}."
            ),
            (Self::RateLimited { resets_at: Some(ts) }, Language::En) => format!(
                "You've reached the usage limit for now. You can try again starting at {ts}."
            ),
            (Self::RateLimited { resets_at: None }, Language::Es) => {
                "Alcanzaste el límite de uso por ahora. Espera un momento antes de volver a intentarlo."
                    .into()
            }
            (Self::RateLimited { resets_at: None }, Language::En) => {
                "You've reached the usage limit for now. Please wait a moment before trying again."
                    .into()
            }
            (Self::Network(_), Language::Es) => {
                "No pudimos conectarnos con el servicio. Revisa tu conexión a internet e inténtalo de nuevo."
                    .into()
            }
            (Self::Network(_), Language::En) => {
                "We couldn't reach the service. Please check your internet connection and try again."
                    .into()
            }
            (Self::Unexpected(_), Language::Es) => {
                "Ocurrió un problema inesperado al comunicarse con el asistente. Inténtalo de nuevo en un momento."
                    .into()
            }
            (Self::Unexpected(_), Language::En) => {
                "Something unexpected happened while talking to the assistant. Please try again in a moment."
                    .into()
            }
        }
    }
}

#[async_trait]
pub trait LlmProvider: Send + Sync {
    async fn list_vision_models(&self) -> Result<Vec<VisionModelInfo>, ProviderError>;
    async fn get_usage(&self) -> Result<UsageSnapshot, ProviderError>;
    async fn complete_turn(&self, req: TurnRequest) -> Result<TurnResponse, ProviderError>;
    async fn stream_turn(
        &self,
        req: TurnRequest,
        cancel: CancellationToken,
        tx: mpsc::Sender<StreamEvent>,
    ) -> Result<TurnResponse, ProviderError> {
        let resp = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            res = self.complete_turn(req) => res?,
        };
        if let Some(ref text) = resp.text {
            if !text.is_empty() {
                let _ = tx.send(StreamEvent::TextDelta(text.clone())).await;
            }
        }
        let _ = tx.send(StreamEvent::Completed(resp.clone())).await;
        Ok(resp)
    }
    fn set_reasoning_mode(&self, _mode: crate::storage::ReasoningMode) {}

    async fn transcribe_audio(
        &self,
        _wav_bytes: &[u8],
        _lang: Language,
        _model_id: &str,
    ) -> Result<String, ProviderError> {
        Err(ProviderError::Unexpected(
            "audio transcription not supported by this provider".into(),
        ))
    }
}

pub fn pick_default_model(models: &[VisionModelInfo]) -> Option<String> {
    for preferred in PREFERRED_DEFAULT_MODELS {
        if let Some(found) = models.iter().find(|m| m.id == preferred) {
            return Some(found.id.clone());
        }
    }
    models.first().map(|m| m.id.clone())
}
