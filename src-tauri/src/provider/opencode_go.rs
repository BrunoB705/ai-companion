use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER, USER_AGENT};
use reqwest::{Client, Response, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::provider::{
    ChatMessage, ContentPart, LlmProvider, MessageContent, ProviderError, ToolCall, ToolDefinition,
    TurnRequest, TurnResponse, UsageSnapshot, VisionModelInfo,
};
use crate::storage::ReasoningMode;

pub const DEFAULT_BASE_URL: &str = "https://opencode.ai/inference/go";
pub const APP_USER_AGENT: &str = "ai-companion-win/0.1.0";

const SESSION_HEADER: &str = "x-opencode-session";

#[derive(Clone)]
pub struct OpenCodeGoProvider {
    client: Client,
    api_key: String,
    base_url: String,
    reasoning_efforts: Arc<Mutex<HashMap<String, Vec<String>>>>,
    reasoning_mode: Arc<Mutex<ReasoningMode>>,
}

impl fmt::Debug for OpenCodeGoProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenCodeGoProvider")
            .field("base_url", &self.base_url)
            .field("api_key", &"[REDACTED]")
            .finish()
    }
}

impl OpenCodeGoProvider {
    pub fn new(api_key: String) -> Self {
        Self::with_base_url(api_key, DEFAULT_BASE_URL)
    }

    pub fn with_base_url(api_key: String, base_url: impl Into<String>) -> Self {
        let client = Client::builder()
            .user_agent(APP_USER_AGENT)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(90))
            .build()
            .expect("failed to initialize HTTP client");

        Self {
            client,
            api_key,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            reasoning_efforts: Arc::new(Mutex::new(HashMap::new())),
            reasoning_mode: Arc::new(Mutex::new(ReasoningMode::Auto)),
        }
    }

    fn preferred_reasoning_effort(&self, model_id: &str) -> Option<&'static str> {
        let mode = self
            .reasoning_mode
            .lock()
            .map(|g| *g)
            .unwrap_or(ReasoningMode::Auto);

        if let Ok(cache) = self.reasoning_efforts.lock() {
            if let Some(efforts) = cache.get(model_id) {
                return pick_effort_for_mode(efforts, mode);
            }
        }

        // Known effort lists from OpenCode Go's catalog before `/v1/models` is fetched.
        let fallback: &[&str] = match model_id {
            "deepseek-v4.1-flash"
            | "deepseek-v4.1-flash-fast"
            | "kimi-k3.1-pro"
            | "kimi-k3.1-pro-fast"
            | "glm-5.3-flash" => &["low", "high", "max"],
            "gpt-6-luna" => &["none", "low", "medium", "high", "xhigh", "max"],
            "claude-haiku-5-5" => &["low", "medium", "high", "xhigh", "max"],
            "hy4-flash" => &["none", "high"],
            _ => return None,
        };
        let owned: Vec<String> = fallback.iter().map(|s| (*s).to_string()).collect();
        pick_effort_for_mode(&owned, mode)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    async fn check_response(&self, response: Response) -> Result<Response, ProviderError> {
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }

        match status {
            StatusCode::UNAUTHORIZED => Err(ProviderError::InvalidApiKey),
            StatusCode::FORBIDDEN => Err(ProviderError::SubscriptionRequired),
            StatusCode::TOO_MANY_REQUESTS => {
                let retry_after = extract_retry_after(response.headers());
                let body = response.text().await.unwrap_or_default();
                let resets_at = retry_after.or_else(|| extract_resets_at_from_body(&body));
                Err(ProviderError::RateLimited { resets_at })
            }
            other => {
                let body = response.text().await.unwrap_or_default();
                Err(ProviderError::Unexpected(format!(
                    "status {}: {}",
                    other.as_u16(),
                    body
                )))
            }
        }
    }
}

#[async_trait]
impl LlmProvider for OpenCodeGoProvider {
    async fn list_vision_models(&self) -> Result<Vec<VisionModelInfo>, ProviderError> {
        let response = self
            .client
            .get(self.url("/v1/models"))
            .bearer_auth(&self.api_key)
            .header(USER_AGENT, APP_USER_AGENT)
            .send()
            .await
            .map_err(|err| ProviderError::Network(err.to_string()))?;

        let response = self.check_response(response).await?;
        let payload: ModelsResponse = response
            .json()
            .await
            .map_err(|err| ProviderError::Unexpected(err.to_string()))?;

        let mut effort_cache = HashMap::new();
        let models = payload
            .data
            .into_iter()
            .filter(is_vision_tool_chat_model)
            .map(|entry| {
                let name = entry
                    .name
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| entry.id.clone());
                let zdr = entry.go.as_ref().and_then(|g| g.zdr).unwrap_or(false);
                let monthly_go_usd = entry
                    .go
                    .as_ref()
                    .and_then(|g| g.monthly_usage.as_ref())
                    .and_then(|m| m.go);
                if let Some(efforts) = entry
                    .capabilities
                    .as_ref()
                    .and_then(|c| c.reasoning.as_ref())
                    .filter(|r| r.supported.unwrap_or(false))
                    .map(|r| r.effort.clone())
                    .filter(|e| !e.is_empty())
                {
                    effort_cache.insert(entry.id.clone(), efforts);
                }

                VisionModelInfo {
                    id: entry.id,
                    name,
                    zdr,
                    monthly_go_usd,
                }
            })
            .collect();

        if let Ok(mut guard) = self.reasoning_efforts.lock() {
            *guard = effort_cache;
        }

        Ok(models)
    }

    async fn get_usage(&self) -> Result<UsageSnapshot, ProviderError> {
        let response = self
            .client
            .get(self.url("/v1/usage"))
            .bearer_auth(&self.api_key)
            .header(USER_AGENT, APP_USER_AGENT)
            .send()
            .await
            .map_err(|err| ProviderError::Network(err.to_string()))?;

        let response = self.check_response(response).await?;
        let payload: UsageResponse = response
            .json()
            .await
            .map_err(|err| ProviderError::Unexpected(err.to_string()))?;

        Ok(payload.usage)
    }

    async fn complete_turn(&self, req: TurnRequest) -> Result<TurnResponse, ProviderError> {
        let mut messages = Vec::with_capacity(req.messages.len() + 1);
        if !req.system_prompt.is_empty() {
            messages.push(WireMessage {
                role: "system".into(),
                content: Some(Value::String(req.system_prompt)),
                tool_calls: None,
                tool_call_id: None,
            });
        }
        messages.extend(req.messages.into_iter().map(to_wire_message));

        let (tools, tool_choice) = if req.tools.is_empty() {
            (None, None)
        } else {
            (
                Some(req.tools.into_iter().map(to_wire_tool).collect()),
                Some("auto"),
            )
        };

        let reasoning_effort = self.preferred_reasoning_effort(&req.model_id);
        let body = ChatCompletionRequest {
            model: req.model_id,
            messages,
            tools,
            tool_choice,
            max_tokens: req.max_tokens,
            reasoning_effort,
        };

        let response = self
            .client
            .post(self.url("/openai/v1/chat/completions"))
            .bearer_auth(&self.api_key)
            .header(USER_AGENT, APP_USER_AGENT)
            .header(SESSION_HEADER, req.session_id)
            .json(&body)
            .send()
            .await
            .map_err(|err| ProviderError::Network(err.to_string()))?;

        let response = self.check_response(response).await?;
        let payload: ChatCompletionResponse = response
            .json()
            .await
            .map_err(|err| ProviderError::Unexpected(err.to_string()))?;

        let choice = payload
            .choices
            .into_iter()
            .next()
            .ok_or_else(|| ProviderError::Unexpected("empty choices in completion response".into()))?;

        let raw_tool_calls = choice.message.tool_calls.unwrap_or_default();
        let mut tool_calls = Vec::with_capacity(raw_tool_calls.len());
        for tc in raw_tool_calls {
            let arguments = if tc.function.arguments.trim().is_empty() {
                Value::Object(serde_json::Map::new())
            } else {
                serde_json::from_str(&tc.function.arguments)
                    .map_err(|err| ProviderError::Unexpected(err.to_string()))?
            };
            tool_calls.push(ToolCall {
                id: tc.id,
                name: tc.function.name,
                arguments,
            });
        }

        Ok(TurnResponse {
            text: choice.message.content,
            tool_calls,
        })
    }

    fn set_reasoning_mode(&self, mode: ReasoningMode) {
        if let Ok(mut guard) = self.reasoning_mode.lock() {
            *guard = mode;
        }
    }
}

fn extract_retry_after(headers: &HeaderMap<HeaderValue>) -> Option<String> {
    headers
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn extract_resets_at_from_body(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    let candidate = value
        .get("resetsAt")
        .and_then(Value::as_str)
        .or_else(|| value.get("error").and_then(|e| e.get("resetsAt")).and_then(Value::as_str))?;
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn is_vision_tool_chat_model(entry: &ModelEntry) -> bool {
    let is_chat = entry.model_type.as_deref() == Some("chat");
    let has_image_input = entry
        .modalities
        .as_ref()
        .is_some_and(|m| m.input.iter().any(|item| item.starts_with("image/")));
    let supports_tools = entry
        .capabilities
        .as_ref()
        .and_then(|c| c.tools.as_ref())
        .and_then(|t| t.supported)
        .unwrap_or(false);

    is_chat && has_image_input && supports_tools
}

fn to_wire_message(msg: ChatMessage) -> WireMessage {
    let content = msg.content.map(|c| match c {
        MessageContent::Text(text) => Value::String(text),
        MessageContent::Parts(parts) => Value::Array(
            parts
                .into_iter()
                .map(|part| match part {
                    ContentPart::Text(text) => serde_json::json!({
                        "type": "text",
                        "text": text,
                    }),
                    ContentPart::ImageJpegBase64(data) => {
                        let url = if data.starts_with("data:") {
                            data
                        } else {
                            format!("data:image/jpeg;base64,{data}")
                        };
                        serde_json::json!({
                            "type": "image_url",
                            "image_url": { "url": url },
                        })
                    }
                })
                .collect(),
        ),
    });

    let tool_calls = if msg.tool_calls.is_empty() {
        None
    } else {
        Some(
            msg.tool_calls
                .into_iter()
                .map(|tc| WireToolCall {
                    id: tc.id,
                    call_type: "function".into(),
                    function: WireToolCallFunction {
                        name: tc.name,
                        arguments: serde_json::to_string(&tc.arguments)
                            .unwrap_or_else(|_| "{}".into()),
                    },
                })
                .collect(),
        )
    };

    WireMessage {
        role: msg.role,
        content,
        tool_calls,
        tool_call_id: msg.tool_call_id,
    }
}

fn to_wire_tool(tool: ToolDefinition) -> WireTool {
    WireTool {
        tool_type: "function",
        function: WireToolFunction {
            name: tool.name,
            description: tool.description,
            parameters: tool.parameters,
        },
    }
}

#[derive(Debug, Deserialize)]
struct ModelsResponse {
    #[serde(default)]
    data: Vec<ModelEntry>,
}

#[derive(Debug, Deserialize)]
struct ModelEntry {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(rename = "type", default)]
    model_type: Option<String>,
    #[serde(default)]
    modalities: Option<ModelModalities>,
    #[serde(default)]
    capabilities: Option<ModelCapabilities>,
    #[serde(default)]
    go: Option<ModelGoInfo>,
}

#[derive(Debug, Deserialize)]
struct ModelModalities {
    #[serde(default)]
    input: Vec<String>,
}

fn pick_effort_for_mode(efforts: &[String], mode: ReasoningMode) -> Option<&'static str> {
    let has = |target: &str| efforts.iter().any(|e| e == target);
    match mode {
        ReasoningMode::Auto => {
            if has("low") {
                Some("low")
            } else if has("none") {
                Some("none")
            } else {
                None
            }
        }
        ReasoningMode::None => {
            if has("none") {
                Some("none")
            } else if has("low") {
                Some("low")
            } else {
                None
            }
        }
        ReasoningMode::Low => {
            if has("low") {
                Some("low")
            } else if has("none") {
                Some("none")
            } else {
                None
            }
        }
        ReasoningMode::High => {
            if has("high") {
                Some("high")
            } else {
                None
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct ModelCapabilities {
    #[serde(default)]
    tools: Option<ToolCapability>,
    #[serde(default)]
    reasoning: Option<ReasoningCapability>,
}

#[derive(Debug, Deserialize)]
struct ReasoningCapability {
    #[serde(default)]
    supported: Option<bool>,
    #[serde(default)]
    effort: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ToolCapability {
    #[serde(default)]
    supported: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct ModelGoInfo {
    #[serde(default)]
    zdr: Option<bool>,
    #[serde(default)]
    monthly_usage: Option<MonthlyUsage>,
}

#[derive(Debug, Deserialize)]
struct MonthlyUsage {
    #[serde(default)]
    go: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct UsageResponse {
    usage: UsageSnapshot,
}

#[derive(Debug, Serialize)]
struct ChatCompletionRequest {
    model: String,
    messages: Vec<WireMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<WireTool>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'static str>,
}

#[derive(Debug, Serialize)]
struct WireMessage {
    role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<Vec<WireToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
}

#[derive(Debug, Serialize)]
struct WireTool {
    #[serde(rename = "type")]
    tool_type: &'static str,
    function: WireToolFunction,
}

#[derive(Debug, Serialize)]
struct WireToolFunction {
    name: String,
    description: String,
    parameters: Value,
}

#[derive(Debug, Serialize, Deserialize)]
struct WireToolCall {
    id: String,
    #[serde(rename = "type", default)]
    call_type: String,
    function: WireToolCallFunction,
}

#[derive(Debug, Serialize, Deserialize)]
struct WireToolCallFunction {
    name: String,
    #[serde(default)]
    arguments: String,
}

#[derive(Debug, Deserialize)]
struct ChatCompletionResponse {
    #[serde(default)]
    choices: Vec<ChatChoice>,
}

#[derive(Debug, Deserialize)]
struct ChatChoice {
    message: ChatChoiceMessage,
}

#[derive(Debug, Deserialize)]
struct ChatChoiceMessage {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<WireToolCall>>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{
        pick_default_model, ChatMessage, ContentPart, LlmProvider, MessageContent, ProviderError,
        ToolDefinition, TurnRequest,
    };
    use crate::storage::Language;
    use serde_json::json;
    use uuid::Uuid;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn filters_vision_tool_models_and_picks_preferred_default() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header("authorization", "Bearer test-key"))
            .and(header("user-agent", APP_USER_AGENT))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    {
                        "id": "text-only-model",
                        "name": "Text Only",
                        "type": "chat",
                        "modalities": { "input": ["text/plain"] },
                        "capabilities": { "tools": { "supported": true } }
                    },
                    {
                        "id": "vision-no-tools",
                        "name": "Vision Without Tools",
                        "type": "chat",
                        "modalities": { "input": ["text/plain", "image/png"] },
                        "capabilities": { "tools": { "supported": false } }
                    },
                    {
                        "id": "embedding-image",
                        "name": "Embedding Model",
                        "type": "embedding",
                        "modalities": { "input": ["image/jpeg"] },
                        "capabilities": { "tools": { "supported": true } }
                    },
                    {
                        "id": "glm-5.3-flash",
                        "name": "GLM 5.3 Flash",
                        "type": "chat",
                        "modalities": { "input": ["text/plain", "image/jpeg"] },
                        "capabilities": { "tools": { "supported": true } },
                        "go": { "zdr": false, "monthly_usage": { "go": 1.5 } }
                    },
                    {
                        "id": "kimi-k3.1-pro",
                        "type": "chat",
                        "modalities": { "input": ["image/webp"] },
                        "capabilities": { "tools": { "supported": true } },
                        "go": { "zdr": true }
                    },
                    {
                        "id": "deepseek-v4.1-flash",
                        "name": "DeepSeek V4.1 Flash",
                        "type": "chat",
                        "modalities": { "input": ["text/plain", "image/png"] },
                        "capabilities": { "tools": { "supported": true } },
                        "go": { "zdr": true, "monthly_usage": { "go": 0.42 } }
                    }
                ]
            })))
            .mount(&server)
            .await;

        let provider = OpenCodeGoProvider::with_base_url("test-key".into(), server.uri());
        let models = provider.list_vision_models().await.unwrap();

        assert_eq!(models.len(), 3);
        assert_eq!(models[0].id, "glm-5.3-flash");
        assert_eq!(models[0].name, "GLM 5.3 Flash");
        assert!(!models[0].zdr);
        assert_eq!(models[0].monthly_go_usd, Some(1.5));

        assert_eq!(models[1].id, "kimi-k3.1-pro");
        assert_eq!(models[1].name, "kimi-k3.1-pro");
        assert!(models[1].zdr);
        assert_eq!(models[1].monthly_go_usd, None);

        assert_eq!(models[2].id, "deepseek-v4.1-flash");
        assert_eq!(models[2].name, "DeepSeek V4.1 Flash");
        assert!(models[2].zdr);
        assert_eq!(models[2].monthly_go_usd, Some(0.42));

        assert_eq!(
            pick_default_model(&models),
            Some("deepseek-v4.1-flash".to_string())
        );
        assert_eq!(
            pick_default_model(&models[..2]),
            Some("kimi-k3.1-pro".to_string())
        );
        assert_eq!(
            pick_default_model(&models[..1]),
            Some("glm-5.3-flash".to_string())
        );
        assert_eq!(
            pick_default_model(&[VisionModelInfo {
                id: "custom-vision".into(),
                name: "Custom".into(),
                zdr: false,
                monthly_go_usd: None,
            }]),
            Some("custom-vision".to_string())
        );
        assert_eq!(pick_default_model(&[]), None);
    }

    #[tokio::test]
    async fn sends_required_opencode_headers_and_parses_tool_calls() {
        let server = MockServer::start().await;
        let session_id = Uuid::new_v4().to_string();

        Mock::given(method("POST"))
            .and(path("/openai/v1/chat/completions"))
            .and(header("authorization", "Bearer secret-go-key"))
            .and(header("user-agent", APP_USER_AGENT))
            .and(header("x-opencode-session", session_id.as_str()))
            .and(body_partial_json(json!({
                "model": "deepseek-v4.1-flash",
                "tool_choice": "auto",
                "max_tokens": 512,
                "messages": [
                    { "role": "system", "content": "You are a helpful desktop companion." },
                    {
                        "role": "user",
                        "content": [
                            { "type": "text", "text": "Click the Save button." },
                            {
                                "type": "image_url",
                                "image_url": { "url": "data:image/jpeg;base64,AAAA" }
                            }
                        ]
                    }
                ]
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "choices": [
                    {
                        "message": {
                            "role": "assistant",
                            "content": "Voy a hacer clic en Guardar.",
                            "tool_calls": [
                                {
                                    "id": "call_1",
                                    "type": "function",
                                    "function": {
                                        "name": "click_at",
                                        "arguments": "{\"x\":120,\"y\":340}"
                                    }
                                },
                                {
                                    "id": "call_2",
                                    "type": "function",
                                    "function": {
                                        "name": "take_screenshot",
                                        "arguments": ""
                                    }
                                }
                            ]
                        }
                    }
                ]
            })))
            .mount(&server)
            .await;

        let provider = OpenCodeGoProvider::with_base_url("secret-go-key".into(), server.uri());
        let response = provider
            .complete_turn(TurnRequest {
                model_id: "deepseek-v4.1-flash".into(),
                session_id,
                system_prompt: "You are a helpful desktop companion.".into(),
                messages: vec![ChatMessage {
                    role: "user".into(),
                    content: Some(MessageContent::Parts(vec![
                        ContentPart::Text("Click the Save button.".into()),
                        ContentPart::ImageJpegBase64("AAAA".into()),
                    ])),
                    tool_calls: vec![],
                    tool_call_id: None,
                }],
                tools: vec![
                    ToolDefinition {
                        name: "click_at".into(),
                        description: "Clicks at coordinates".into(),
                        parameters: json!({
                            "type": "object",
                            "properties": {
                                "x": { "type": "integer" },
                                "y": { "type": "integer" }
                            }
                        }),
                    },
                    ToolDefinition {
                        name: "take_screenshot".into(),
                        description: "Takes a screenshot".into(),
                        parameters: json!({ "type": "object", "properties": {} }),
                    },
                ],
                max_tokens: Some(512),
            })
            .await
            .unwrap();

        assert_eq!(response.text.as_deref(), Some("Voy a hacer clic en Guardar."));
        assert_eq!(response.tool_calls.len(), 2);
        assert_eq!(response.tool_calls[0].id, "call_1");
        assert_eq!(response.tool_calls[0].name, "click_at");
        assert_eq!(response.tool_calls[0].arguments, json!({ "x": 120, "y": 340 }));
        assert_eq!(response.tool_calls[1].id, "call_2");
        assert_eq!(response.tool_calls[1].name, "take_screenshot");
        assert_eq!(response.tool_calls[1].arguments, json!({}));
    }

    #[tokio::test]
    async fn maps_401_403_429_to_friendly_bilingual_errors() {
        let server = MockServer::start().await;
        let provider = OpenCodeGoProvider::with_base_url("bad-key".into(), server.uri());

        // 401 -> InvalidApiKey
        Mock::given(method("GET"))
            .and(path("/v1/usage"))
            .respond_with(ResponseTemplate::new(401))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        let err_401 = provider.get_usage().await.unwrap_err();
        assert_eq!(err_401, ProviderError::InvalidApiKey);

        // 403 -> SubscriptionRequired
        Mock::given(method("GET"))
            .and(path("/v1/usage"))
            .respond_with(ResponseTemplate::new(403))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        let err_403 = provider.get_usage().await.unwrap_err();
        assert_eq!(err_403, ProviderError::SubscriptionRequired);

        // 429 with Retry-After header -> RateLimited
        let reset_header = "2026-12-21T01:00:00Z";
        Mock::given(method("GET"))
            .and(path("/v1/usage"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", reset_header))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        let err_429_header = provider.get_usage().await.unwrap_err();
        assert_eq!(
            err_429_header,
            ProviderError::RateLimited {
                resets_at: Some(reset_header.into())
            }
        );

        // 429 with JSON error.resetsAt -> RateLimited
        let reset_body = "2026-12-21T02:30:00Z";
        Mock::given(method("GET"))
            .and(path("/v1/usage"))
            .respond_with(ResponseTemplate::new(429).set_body_json(json!({
                "error": { "resetsAt": reset_body }
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        let err_429_body = provider.get_usage().await.unwrap_err();
        assert_eq!(
            err_429_body,
            ProviderError::RateLimited {
                resets_at: Some(reset_body.into())
            }
        );

        let all_errors = [
            err_401,
            err_403,
            err_429_header.clone(),
            err_429_body.clone(),
            ProviderError::Network("connection reset by peer".into()),
            ProviderError::Unexpected("HTTP 500 internal trace".into()),
        ];

        for err in &all_errors {
            for lang in [Language::Es, Language::En] {
                let msg = err.user_message(lang);
                assert!(!msg.trim().is_empty());
                assert!(!msg.contains("401"), "leaked 401 in: {msg}");
                assert!(!msg.contains("403"), "leaked 403 in: {msg}");
                assert!(!msg.contains("429"), "leaked 429 in: {msg}");
                assert!(!msg.to_uppercase().contains("HTTP"), "leaked HTTP in: {msg}");
            }
        }

        assert!(err_429_header
            .user_message(Language::Es)
            .contains(reset_header));
        assert!(err_429_header
            .user_message(Language::En)
            .contains(reset_header));
        assert!(err_429_body
            .user_message(Language::Es)
            .contains(reset_body));
        assert!(err_429_body
            .user_message(Language::En)
            .contains(reset_body));
    }

    #[tokio::test]
    async fn parses_usage_endpoint() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/usage"))
            .and(header("authorization", "Bearer usage-key"))
            .and(header("user-agent", APP_USER_AGENT))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "usage": {
                    "rolling": {
                        "status": "ok",
                        "percent": 18,
                        "resetsAt": "2026-12-21T03:00:00Z"
                    },
                    "weekly": {
                        "status": "ok",
                        "percent": 42,
                        "resetsAt": "2026-12-27T00:00:00Z"
                    },
                    "monthly": {
                        "status": "warning",
                        "percent": 81,
                        "resetsAt": "2027-01-01T00:00:00Z"
                    }
                }
            })))
            .mount(&server)
            .await;

        let provider = OpenCodeGoProvider::with_base_url("usage-key".into(), server.uri());
        let usage = provider.get_usage().await.unwrap();

        assert_eq!(usage.rolling.status, "ok");
        assert_eq!(usage.rolling.percent, 18);
        assert_eq!(usage.rolling.resets_at, "2026-12-21T03:00:00Z");

        assert_eq!(usage.weekly.status, "ok");
        assert_eq!(usage.weekly.percent, 42);
        assert_eq!(usage.weekly.resets_at, "2026-12-27T00:00:00Z");

        assert_eq!(usage.monthly.status, "warning");
        assert_eq!(usage.monthly.percent, 81);
        assert_eq!(usage.monthly.resets_at, "2027-01-01T00:00:00Z");
    }

    #[tokio::test]
    async fn tolerates_null_tool_calls_in_completion_response() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/openai/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "choices": [
                    {
                        "message": {
                            "role": "assistant",
                            "content": "Listo.",
                            "tool_calls": null
                        }
                    }
                ]
            })))
            .mount(&server)
            .await;

        let provider = OpenCodeGoProvider::with_base_url("test-key".into(), server.uri());
        let response = provider
            .complete_turn(TurnRequest {
                model_id: "deepseek-v4.1-flash".into(),
                session_id: Uuid::new_v4().to_string(),
                system_prompt: "Helper".into(),
                messages: vec![ChatMessage {
                    role: "user".into(),
                    content: Some(MessageContent::Text("Hola".into())),
                    tool_calls: vec![],
                    tool_call_id: None,
                }],
                tools: vec![],
                max_tokens: None,
            })
            .await
            .unwrap();

        assert_eq!(response.text.as_deref(), Some("Listo."));
        assert!(response.tool_calls.is_empty());
    }

    #[tokio::test]
    async fn sends_low_reasoning_effort_for_supported_models() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/openai/v1/chat/completions"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "model": "deepseek-v4.1-flash",
                "reasoning_effort": "low"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{
                    "message": { "role": "assistant", "content": "Rápido." }
                }]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let provider = OpenCodeGoProvider::with_base_url("test-key".into(), server.uri());
        let response = provider
            .complete_turn(TurnRequest {
                model_id: "deepseek-v4.1-flash".into(),
                session_id: Uuid::new_v4().to_string(),
                system_prompt: "Helper".into(),
                messages: vec![ChatMessage {
                    role: "user".into(),
                    content: Some(MessageContent::Text("Hola".into())),
                    tool_calls: vec![],
                    tool_call_id: None,
                }],
                tools: vec![],
                max_tokens: None,
            })
            .await
            .unwrap();

        assert_eq!(response.text.as_deref(), Some("Rápido."));
        assert_eq!(provider.preferred_reasoning_effort("hy4-flash"), Some("none"));
        assert_eq!(provider.preferred_reasoning_effort("unknown-model"), None);

        provider.set_reasoning_mode(ReasoningMode::None);
        assert_eq!(provider.preferred_reasoning_effort("gpt-6-luna"), Some("none"));
        assert_eq!(provider.preferred_reasoning_effort("deepseek-v4.1-flash"), Some("low"));
        provider.set_reasoning_mode(ReasoningMode::High);
        assert_eq!(provider.preferred_reasoning_effort("hy4-flash"), Some("high"));
    }
}
