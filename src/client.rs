use std::{collections::BTreeMap, fmt, time::Duration};

use reqwest::{Method, Response, Url, header};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;

pub const DEFAULT_BASE_URL: &str = "https://api.urouter.net";
pub type Result<T> = std::result::Result<T, Error>;

/// Correlation ID from the transport, kept separately from response or job IDs.
#[derive(Debug)]
pub struct Reply<T> {
    pub request_id: Option<String>,
    pub value: T,
}

/// Recovery hints returned with a rejected or unresolved operation.
#[derive(Debug)]
pub struct RecoveryHeaders {
    pub retry_after: Option<String>,
    pub job_id: Option<String>,
    pub location: Option<String>,
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("uRouter HTTP {status} ({code}): {message}")]
    Api {
        status: u16,
        code: String,
        message: String,
        request_id: Option<String>,
        headers: Box<RecoveryHeaders>,
    },
    #[error("HTTP transport failed: {source}")]
    Transport {
        #[source]
        source: reqwest::Error,
        request_id: Option<String>,
    },
    #[error("Invalid API response: {message}")]
    Protocol {
        message: String,
        request_id: Option<String>,
    },
    #[error("Stream failed ({code}): {message}")]
    StreamFailure {
        code: String,
        message: String,
        request_id: Option<String>,
    },
    #[error("Stream ended before its terminal event")]
    Interrupted { request_id: Option<String> },
}

impl Error {
    /// Original media job ID supplied with an HTTP error. Both the public
    /// `X-uRouter-Job-ID` header and the managed customer's `X-Job-ID` work.
    /// Recover a speech job using the same client and its configured origin.
    ///
    /// ```no_run
    /// use urouter_sdk::{Client, Error, MediaJob, MediaKind, Result};
    ///
    /// async fn recover_speech(client: &Client, error: &Error) -> Result<Option<MediaJob>> {
    ///     match error.job_id() {
    ///         Some(id) => client.media().job(MediaKind::Speech, id).await.map(Some),
    ///         None => Ok(None),
    ///     }
    /// }
    /// ```
    pub fn job_id(&self) -> Option<&str> {
        match self {
            Self::Api { headers, .. } => headers.job_id.as_deref(),
            _ => None,
        }
    }

    pub fn request_id(&self) -> Option<&str> {
        match self {
            Self::Api { request_id, .. }
            | Self::Transport { request_id, .. }
            | Self::StreamFailure { request_id, .. }
            | Self::Protocol { request_id, .. }
            | Self::Interrupted { request_id } => request_id.as_deref(),
            Self::Invalid(_) => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct RequestOptions {
    pub idempotency_key: Option<String>,
    pub price_quote: Option<String>,
    pub anthropic_version: Option<String>,
    pub anthropic_beta: Option<String>,
}

impl RequestOptions {
    /// Persist this key with the exact payload before dispatch.
    pub fn with_idempotency_key(mut self, key: impl Into<String>) -> Self {
        self.idempotency_key = Some(key.into());
        self
    }

    /// Apply a managed customer's quote to its identical payload.
    pub fn with_price_quote(mut self, quote_id: impl Into<String>) -> Self {
        self.price_quote = Some(quote_id.into());
        self
    }
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: Url,
    authorization: Option<header::HeaderValue>,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

impl Client {
    pub fn new(key: impl AsRef<str>) -> Result<Self> {
        Self::with_base_url(DEFAULT_BASE_URL, Some(key.as_ref()))
    }

    pub fn from_env() -> Result<Self> {
        let key = std::env::var("UROUTER_API_KEY")
            .map_err(|_| Error::Invalid("UROUTER_API_KEY must be set".into()))?;
        Self::new(key)
    }

    /// Access the public catalog without a credential.
    pub fn public() -> Result<Self> {
        Self::with_base_url(DEFAULT_BASE_URL, None)
    }

    /// Set a trusted API origin, optionally including a prefix such as `/gateway`.
    /// HTTP is accepted only for local development. The client never follows redirects.
    pub fn with_base_url(base: &str, key: Option<&str>) -> Result<Self> {
        let base = Url::parse(base).map_err(|_| Error::Invalid("Invalid base URL".into()))?;
        let loopback = matches!(base.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if !(base.scheme() == "https" || base.scheme() == "http" && loopback)
            || base.host().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(Error::Invalid(
                "Use a trusted HTTPS base URL or local loopback HTTP URL".into(),
            ));
        }
        let authorization = key
            .map(|key| {
                if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
                    return Err(Error::Invalid("Expected a nonempty bearer token".into()));
                }
                let mut auth = header::HeaderValue::from_str(&format!("Bearer {key}"))
                    .map_err(|_| Error::Invalid("Invalid bearer token".into()))?;
                auth.set_sensitive(true);
                Ok(auth)
            })
            .transpose()?;
        let http = reqwest::Client::builder()
            .user_agent(concat!("urouter-sdk-rust/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(240))
            .build()
            .map_err(|source| Error::Transport {
                source,
                request_id: None,
            })?;
        Ok(Self {
            http,
            base,
            authorization,
        })
    }

    async fn request(
        &self,
        method: Method,
        segments: &[&str],
        query: &[(&str, &str)],
        body: Option<&Value>,
        options: &RequestOptions,
    ) -> Result<Response> {
        let mut url = self.base.clone();
        {
            let mut path = url
                .path_segments_mut()
                .map_err(|_| Error::Invalid("Invalid base URL".into()))?;
            path.pop_if_empty();
            for segment in segments {
                if matches!(*segment, "" | "." | "..") {
                    return Err(Error::Invalid(
                        "Expected a nonempty resource identifier".into(),
                    ));
                }
                path.push(segment);
            }
        }
        let mut builder = self.http.request(method, url).query(query);
        if let Some(auth) = &self.authorization {
            builder = builder.header(header::AUTHORIZATION, auth.clone());
        }
        if let Some(key) = &options.idempotency_key {
            if key.trim().is_empty() || key.len() > 200 {
                return Err(Error::Invalid(
                    "An idempotency key must contain 1–200 characters".into(),
                ));
            }
            builder = builder.header("idempotency-key", checked_header(key)?);
        }
        for (name, value) in [
            ("x-price-quote", &options.price_quote),
            ("anthropic-version", &options.anthropic_version),
            ("anthropic-beta", &options.anthropic_beta),
        ] {
            if let Some(value) = value {
                builder = builder.header(name, checked_header(value)?);
            }
        }
        if let Some(body) = body {
            builder = builder.json(body);
        }
        let response = builder.send().await.map_err(|source| Error::Transport {
            source,
            request_id: None,
        })?;
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status().as_u16();
        let header_id = request_id(&response);
        let retry_after = header_string(&response, "retry-after");
        let job_id = header_string(&response, "x-urouter-job-id")
            .or_else(|| header_string(&response, "x-job-id"));
        let location = header_string(&response, "location");
        let body = response.json::<Value>().await.unwrap_or_default();
        let error = body.get("error").unwrap_or(&body);
        let code = error
            .get("code")
            .or_else(|| error.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("http_error")
            .to_owned();
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("API request failed")
            .to_owned();
        let request_id = header_id.or_else(|| {
            error
                .get("request_id")
                .or_else(|| body.get("request_id"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
        Err(Error::Api {
            status,
            code,
            message,
            request_id,
            headers: Box::new(RecoveryHeaders {
                retry_after,
                job_id,
                location,
            }),
        })
    }

    pub(crate) async fn raw(
        &self,
        method: Method,
        segments: &[&str],
        body: Option<&Value>,
        options: &RequestOptions,
    ) -> Result<Response> {
        self.request(method, segments, &[], body, options).await
    }

    pub(crate) async fn get<T: DeserializeOwned>(
        &self,
        segments: &[&str],
        query: &[(&str, &str)],
    ) -> Result<T> {
        let response = self
            .request(
                Method::GET,
                segments,
                query,
                None,
                &RequestOptions::default(),
            )
            .await?;
        Ok(decode(response).await?.value)
    }

    pub(crate) async fn send<T: DeserializeOwned>(
        &self,
        method: Method,
        segments: &[&str],
        body: Option<&Value>,
        options: &RequestOptions,
    ) -> Result<T> {
        Ok(decode(self.raw(method, segments, body, options).await?)
            .await?
            .value)
    }

    /// Inspect the original execution, hold, and settled amount with its owner's key.
    pub async fn request_status(&self, id: &str) -> Result<RequestStatus> {
        self.get(&["v1", "requests", id], &[]).await
    }

    /// Send a non-streaming OpenAI-compatible Chat Completions payload.
    pub async fn chat_completion(
        &self,
        body: &Value,
        options: &RequestOptions,
    ) -> Result<Reply<Value>> {
        if body.get("stream") == Some(&Value::Bool(true)) {
            return Err(Error::Invalid(
                "chat_completion accepts non-streaming requests".into(),
            ));
        }
        decode(
            self.raw(
                Method::POST,
                &["v1", "chat", "completions"],
                Some(body),
                options,
            )
            .await?,
        )
        .await
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct RequestStatus {
    pub id: String,
    pub state: String,
    pub financial_state: String,
    pub reserved_usd: String,
    pub settled_usd: Option<String>,
    pub failure_code: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

fn checked_header(value: &str) -> Result<header::HeaderValue> {
    header::HeaderValue::from_str(value)
        .map_err(|_| Error::Invalid("Invalid request header value".into()))
}

fn header_string(response: &Response, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)?
        .to_str()
        .ok()
        .map(str::to_owned)
}

pub(crate) fn request_id(response: &Response) -> Option<String> {
    header_string(response, "x-request-id")
}

pub(crate) async fn decode<T: DeserializeOwned>(response: Response) -> Result<Reply<T>> {
    let request_id = request_id(&response);
    let bytes = response.bytes().await.map_err(|source| Error::Transport {
        source,
        request_id: request_id.clone(),
    })?;
    let value = serde_json::from_slice(&bytes).map_err(|e| Error::Protocol {
        message: e.to_string(),
        request_id: request_id.clone(),
    })?;
    Ok(Reply { request_id, value })
}
