use std::collections::BTreeMap;

use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Client, Error, Reply, RequestOptions, ResponseStream, Result, decode};

/// A Responses turn. `input` can be text or a full array of messages and tool items.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResponseRequest {
    pub model: String,
    pub input: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub store: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_response_id: Option<String>,
    /// Additional documented request settings, such as `text` and `reasoning`.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl ResponseRequest {
    pub fn new(model: impl Into<String>, input: impl Into<Value>) -> Self {
        Self {
            model: model.into(),
            input: input.into(),
            instructions: None,
            max_output_tokens: None,
            tools: Vec::new(),
            tool_choice: None,
            store: None,
            previous_response_id: None,
            extra: BTreeMap::new(),
        }
    }

    /// Use the same payload for a managed customer quote and inference.
    pub fn payload(&self, stream: bool) -> Result<Value> {
        let mut value = serde_json::to_value(self).map_err(|e| Error::Invalid(e.to_string()))?;
        if stream {
            value["stream"] = Value::Bool(true);
        } else if value.get("stream") == Some(&Value::Bool(true)) {
            return Err(Error::Invalid(
                "Use stream_response for a streaming payload".into(),
            ));
        }
        Ok(value)
    }

    /// Build the next turn from results already approved and executed by the caller.
    /// Saved responses use their response ID. Stateless turns replay the original
    /// input and verbatim output items, preserving phases, namespaces and call IDs.
    /// The caller can opt in to storing the new turn or forcing a new tool choice.
    pub fn continue_with(&self, response: &Response, results: Vec<Value>) -> Result<Self> {
        if response.status != "completed" {
            return Err(Error::Invalid(
                "Continue tools only from a completed response".into(),
            ));
        }
        let mut next = self.clone();
        next.tool_choice = None;
        next.store = None;
        next.extra.remove("stream");
        if response.store {
            next.previous_response_id = Some(response.id.clone());
            next.input = Value::Array(results);
        } else {
            let mut history = match &self.input {
                Value::String(text) => vec![json!({"role": "user", "content": text})],
                Value::Array(items) => items.clone(),
                _ => {
                    return Err(Error::Invalid(
                        "Expected text or an input item array".into(),
                    ));
                }
            };
            history.extend(response.output.iter().cloned());
            history.extend(results);
            next.input = Value::Array(history);
        }
        Ok(next)
    }
}

/// Declare a client-owned function with a JSON Schema for its arguments.
pub fn function_tool(name: &str, description: &str, parameters: Value) -> Value {
    json!({"type":"function", "name":name, "description":description, "parameters":parameters})
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Response {
    pub id: String,
    pub status: String,
    pub output: Vec<Value>,
    #[serde(default)]
    pub store: bool,
    pub usage: Option<Usage>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Response {
    pub fn output_text(&self) -> String {
        self.output
            .iter()
            .filter(|item| item["type"] == "message")
            .filter_map(|item| item["content"].as_array())
            .flatten()
            .filter(|block| block["type"] == "output_text")
            .filter_map(|block| block["text"].as_str())
            .collect()
    }

    /// Read completed function calls for application review. Partial items from
    /// an incomplete response cannot become executable via this helper.
    pub fn function_calls(&self) -> Result<Vec<FunctionCall>> {
        if self.status != "completed" {
            return Err(Error::Invalid(
                "Function review requires a completed response".into(),
            ));
        }
        self.output
            .iter()
            .filter(|item| {
                item["type"] == "function_call"
                    && item
                        .get("status")
                        .is_none_or(|status| status == "completed")
            })
            .map(|item| {
                serde_json::from_value(item.clone()).map_err(|e| Error::Invalid(e.to_string()))
            })
            .collect()
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct FunctionCall {
    pub name: String,
    pub namespace: Option<String>,
    pub call_id: String,
    /// Raw arguments from the model, available for display even if malformed.
    pub arguments: String,
}

pub enum ToolDecision {
    Approve,
    Edit(Value),
    Cancel,
}

/// An approved call is data. The application still validates the function name,
/// namespace, arguments and permissions before invoking its own implementation.
#[derive(Debug)]
pub struct ApprovedCall {
    pub name: String,
    pub namespace: Option<String>,
    pub call_id: String,
    pub arguments: Value,
}

impl FunctionCall {
    pub fn review(&self, decision: ToolDecision) -> Result<Option<ApprovedCall>> {
        let arguments: Value = match decision {
            ToolDecision::Cancel => return Ok(None),
            ToolDecision::Approve => serde_json::from_str(&self.arguments)
                .map_err(|e| Error::Invalid(format!("Invalid function arguments: {e}")))?,
            ToolDecision::Edit(value) => value,
        };
        if !arguments.is_object() {
            return Err(Error::Invalid(
                "Function arguments must be a JSON object".into(),
            ));
        }
        Ok(Some(ApprovedCall {
            name: self.name.clone(),
            namespace: self.namespace.clone(),
            call_id: self.call_id.clone(),
            arguments,
        }))
    }
}

impl ApprovedCall {
    pub fn output(&self, value: impl Into<String>) -> Value {
        json!({"type":"function_call_output", "call_id":self.call_id, "output":value.into()})
    }
}

#[derive(Debug, Deserialize)]
pub struct DeletedResponse {
    pub id: String,
    pub deleted: bool,
}

impl Client {
    pub async fn create_response(
        &self,
        request: &ResponseRequest,
        options: &RequestOptions,
    ) -> Result<Reply<Response>> {
        decode(
            self.raw(
                Method::POST,
                &["v1", "responses"],
                Some(&request.payload(false)?),
                options,
            )
            .await?,
        )
        .await
    }

    pub async fn stream_response(
        &self,
        request: &ResponseRequest,
        options: &RequestOptions,
    ) -> Result<ResponseStream> {
        ResponseStream::new(
            self.raw(
                Method::POST,
                &["v1", "responses"],
                Some(&request.payload(true)?),
                options,
            )
            .await?,
        )
    }

    pub async fn retrieve_response(&self, id: &str) -> Result<Response> {
        self.get(&["v1", "responses", id], &[]).await
    }

    pub async fn delete_response(&self, id: &str) -> Result<DeletedResponse> {
        self.send(
            Method::DELETE,
            &["v1", "responses", id],
            None,
            &RequestOptions::default(),
        )
        .await
    }
}
