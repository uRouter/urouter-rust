use std::collections::BTreeMap;

use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{ChatStream, Client, Error, RequestOptions, Result};

/// A Chat Completions request. Message objects retain tool calls, reasoning
/// content, multimodal blocks and the caller's conversation history.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_options: Option<ChatStreamOptions>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatStreamOptions {
    pub include_usage: bool,
}

impl ChatRequest {
    pub fn new(model: impl Into<String>, prompt: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            messages: vec![json!({"role":"user","content":prompt.into()})],
            max_tokens: None,
            stream_options: None,
            extra: BTreeMap::new(),
        }
    }

    /// Use this exact payload when quoting the streamed operation.
    pub fn streaming_payload(&self) -> Result<Value> {
        let mut payload = serde_json::to_value(self).map_err(|e| Error::Invalid(e.to_string()))?;
        payload["stream"] = Value::Bool(true);
        Ok(payload)
    }
}

/// Chat Completions delivers usage in a final chunk with an empty choices array.
#[derive(Debug, Deserialize)]
pub struct ChatChunk {
    pub id: String,
    pub model: String,
    pub choices: Vec<ChatChoice>,
    pub usage: Option<ChatUsage>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Deserialize)]
pub struct ChatChoice {
    pub index: u32,
    pub delta: ChatDelta,
    pub finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ChatDelta {
    pub role: Option<String>,
    pub content: Option<String>,
    pub reasoning_content: Option<String>,
    pub refusal: Option<String>,
    pub tool_calls: Option<Vec<ChatToolDelta>>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Deserialize)]
pub struct ChatToolDelta {
    pub index: u32,
    pub id: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub function: Option<FunctionDelta>,
}

#[derive(Debug, Deserialize)]
pub struct FunctionDelta {
    pub name: Option<String>,
    pub arguments: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ChatUsage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Client {
    pub async fn stream_chat_completion(
        &self,
        request: &ChatRequest,
        options: &RequestOptions,
    ) -> Result<ChatStream> {
        ChatStream::from_chat(
            self.raw(
                Method::POST,
                &["v1", "chat", "completions"],
                Some(&request.streaming_payload()?),
                options,
            )
            .await?,
        )
    }
}
