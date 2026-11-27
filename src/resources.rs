//! Model discovery, exact-payload quotes, media jobs, and enrolled reseller accounts.
use std::collections::BTreeMap;

use reqwest::{Method, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Client, Reply, RequestOptions, Result, decode};

/// A decimal USD amount and the quantity to which it applies. Preserve both
/// fields when displaying or storing a price.
#[derive(Clone, Debug, Deserialize)]
pub struct Rate {
    pub usd: String,
    pub unit: String,
}

/// The available credit required for the options used in discovery. The
/// platform can select a supported default and return it in `parameters`.
#[derive(Clone, Debug, Deserialize)]
pub struct CreditRequirement {
    pub usd: String,
    pub output_tokens: Option<u64>,
    pub parameters: Option<Value>,
    pub basis: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ModelInfo {
    pub name: Option<String>,
    pub availability: String,
    pub input_modalities: Option<Vec<String>>,
    pub output_modalities: Option<Vec<String>>,
    pub supported_parameters: Option<Vec<String>>,
    pub text_available: Option<bool>,
    pub text_image_available: Option<bool>,
    pub image_reference_available: Option<bool>,
    pub context_length: Option<u64>,
    pub max_output_tokens: Option<u64>,
    #[serde(default)]
    pub rates: BTreeMap<String, Rate>,
    #[serde(default)]
    pub live_rates: BTreeMap<String, Rate>,
    pub required_credit: Option<CreditRequirement>,
    pub minimum_credit: Option<CreditRequirement>,
    pub quote_required: Option<bool>,
    pub options: Option<Value>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum CatalogDetails {
    Public { urouter: ModelInfo },
    Customer(ModelInfo),
}

#[derive(Clone, Debug, Deserialize)]
pub struct CatalogModel {
    pub id: String,
    pub owned_by: Option<String>,
    pub created: Option<u64>,
    #[serde(flatten)]
    pub details: CatalogDetails,
}

impl CatalogModel {
    /// Common access to public discovery metadata and a customer's final prices.
    pub fn info(&self) -> &ModelInfo {
        match &self.details {
            CatalogDetails::Public { urouter } => urouter,
            CatalogDetails::Customer(info) => info,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct CatalogSnapshot {
    pub version: String,
    pub as_of: Option<String>,
    pub stale: bool,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Catalog {
    pub data: Vec<CatalogModel>,
    pub catalog: CatalogSnapshot,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub enum TextProtocol {
    ChatCompletions,
    Responses,
    Messages,
    Completions,
}

#[derive(Clone, Copy, Debug)]
pub enum QuoteKind {
    Text(TextProtocol),
    Image,
    Video,
    Music,
    Speech,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Quote {
    pub id: String,
    pub model: String,
    pub kind: String,
    pub maximum_authorization_usd: String,
    pub expires_at: String,
    pub currency: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Client {
    /// Use discovery parameters such as `("kind", "video")` and
    /// `("duration_seconds", "5")` to price a particular selection.
    pub async fn models(&self, query: &[(&str, &str)]) -> Result<Catalog> {
        self.get(&["v1", "models"], query).await
    }

    /// Quote an exact execution payload using an enrolled customer credential.
    /// A quote does not start or fund a generation. Supply its ID and the same
    /// body and protocol headers when submitting before expiry.
    pub async fn quote(
        &self,
        kind: QuoteKind,
        payload: &Value,
        options: &RequestOptions,
    ) -> Result<Quote> {
        let body = match kind {
            QuoteKind::Text(protocol) => {
                let wire_protocol = match protocol {
                    TextProtocol::ChatCompletions => "chat_completions",
                    TextProtocol::Responses => "responses",
                    TextProtocol::Messages => "messages",
                    TextProtocol::Completions => "completions",
                };
                json!({"kind": "text", "protocol": wire_protocol, "payload": payload})
            }
            QuoteKind::Image => json!({"kind": "image", "payload": payload}),
            QuoteKind::Video => json!({"kind": "video", "payload": payload}),
            QuoteKind::Music => json!({"kind": "music", "payload": payload}),
            QuoteKind::Speech => json!({"kind": "speech", "payload": payload}),
        };
        self.send(Method::POST, &["v1", "quotes"], Some(&body), options)
            .await
    }

    pub fn media(&self) -> Media<'_> {
        Media(self)
    }

    /// Use a server-side reseller management key for this namespace.
    pub fn reseller(&self) -> Reseller<'_> {
        Reseller(self)
    }

    /// Use the customer's scoped inference key for this namespace.
    pub fn account(&self) -> CustomerAccount<'_> {
        CustomerAccount(self)
    }
}

/// Video and music accept asynchronous creation and cancellation.
#[derive(Clone, Copy, Debug)]
pub enum JobKind {
    Video,
    Music,
}

/// All media job types that can be retrieved using an owned job ID.
#[derive(Clone, Copy, Debug)]
pub enum MediaKind {
    Video,
    Music,
    Speech,
}

impl From<JobKind> for MediaKind {
    fn from(kind: JobKind) -> Self {
        match kind {
            JobKind::Video => Self::Video,
            JobKind::Music => Self::Music,
        }
    }
}

impl MediaKind {
    fn segments(self) -> &'static [&'static str] {
        match self {
            Self::Video => &["v1", "video", "generations"],
            Self::Music => &["v1", "music", "generations"],
            Self::Speech => &["v1", "audio", "speech", "jobs"],
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Artifact {
    pub artifact_index: u32,
    pub content_type: String,
    pub download_path: String,
    pub bytes: Option<u64>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct MediaJob {
    pub id: String,
    pub kind: String,
    pub model: String,
    pub status: String,
    pub cancel_requested: bool,
    pub financial_state: String,
    pub reserved_usd: String,
    pub settled_usd: Option<String>,
    pub result_state: String,
    pub result_expires_at: Option<String>,
    pub results: Vec<Artifact>,
    pub error: Option<Value>,
    pub result_error: Option<Value>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// One image as encoded by the image API.
#[derive(Deserialize)]
pub struct ImageData {
    pub b64_json: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Deserialize)]
pub struct ImageResult {
    pub data: Vec<ImageData>,
    pub created: Option<u64>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// Create media and recover previously submitted jobs.
pub struct Media<'a>(&'a Client);

impl Media<'_> {
    /// Persist the idempotency key before submitting, and retain the job ID.
    pub async fn create_job(
        &self,
        kind: JobKind,
        payload: &Value,
        options: &RequestOptions,
    ) -> Result<MediaJob> {
        self.0
            .send(
                Method::POST,
                MediaKind::from(kind).segments(),
                Some(payload),
                options,
            )
            .await
    }

    pub async fn job(&self, kind: MediaKind, id: &str) -> Result<MediaJob> {
        let mut path = kind.segments().to_vec();
        path.push(id);
        self.0.get(&path, &[]).await
    }

    /// Requests cancellation. Read the same job to observe execution and billing.
    pub async fn cancel(&self, kind: JobKind, id: &str) -> Result<MediaJob> {
        let mut path = MediaKind::from(kind).segments().to_vec();
        path.push(id);
        self.0
            .send(Method::DELETE, &path, None, &RequestOptions::default())
            .await
    }

    /// Stream an authorized response via `Response::chunk` or `bytes_stream`.
    /// Use the job kind, job ID, and returned artifact index to address the file.
    pub async fn artifact(&self, kind: MediaKind, id: &str, index: u32) -> Result<Response> {
        let index = index.to_string();
        let mut path = kind.segments().to_vec();
        path.extend([id, "artifacts", index.as_str()]);
        self.0
            .raw(Method::GET, &path, None, &RequestOptions::default())
            .await
    }

    /// Returns the audio response with content type and recovery headers intact.
    pub async fn speech(&self, payload: &Value, options: &RequestOptions) -> Result<Response> {
        self.0
            .raw(
                Method::POST,
                &["v1", "audio", "speech"],
                Some(payload),
                options,
            )
            .await
    }

    /// Returns base64 images and the request ID needed for recovery.
    pub async fn images(
        &self,
        payload: &Value,
        options: &RequestOptions,
    ) -> Result<Reply<ImageResult>> {
        let response = self
            .0
            .raw(
                Method::POST,
                &["v1", "images", "generations"],
                Some(payload),
                options,
            )
            .await?;
        decode(response).await
    }

    pub async fn image_result(&self, request_id: &str) -> Result<ImageResult> {
        self.0
            .get(&["v1", "images", "requests", request_id], &[])
            .await
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Enrollment {
    pub id: String,
    pub status: String,
    pub branding: Value,
    pub permissions: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Subaccount {
    pub id: String,
    pub name: String,
    pub external_id: Option<String>,
    pub status: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Page<T> {
    pub data: Vec<T>,
    pub next_cursor: Option<String>,
}

/// Store the secret on first issuance. Repeated requests may return only the
/// key metadata. This type deliberately omits Debug to prevent accidental logs.
#[derive(Deserialize)]
pub struct IssuedKey {
    pub key: Value,
    pub secret: Option<String>,
    pub secret_available: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Balance {
    pub balance_usd: String,
    pub reserved_usd: String,
    pub available_usd: String,
    pub currency: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Receipt {
    pub id: String,
    pub request_id: String,
    pub charged_usd: String,
    pub refunded_usd: String,
    pub net_usd: String,
    pub currency: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// Enrolled management API. Keep its credential and owner-side data on your server.
pub struct Reseller<'a>(&'a Client);

impl Reseller<'_> {
    pub async fn enrollment(&self) -> Result<Enrollment> {
        self.0.get(&["v1", "reseller"], &[]).await
    }

    /// Final customer-safe prices, including the saved markup.
    pub async fn catalog(&self, query: &[(&str, &str)]) -> Result<Catalog> {
        self.0.get(&["v1", "reseller", "catalog"], query).await
    }

    pub async fn catalog_model(&self, model: &str, query: &[(&str, &str)]) -> Result<Value> {
        self.0
            .get(&["v1", "reseller", "catalog", model], query)
            .await
    }

    pub async fn services(&self) -> Result<Value> {
        self.0
            .get(&["v1", "reseller", "catalog", "services"], &[])
            .await
    }

    pub async fn subaccounts(&self, query: &[(&str, &str)]) -> Result<Page<Subaccount>> {
        self.0.get(&["v1", "reseller", "subaccounts"], query).await
    }

    pub async fn subaccount(&self, id: &str) -> Result<Value> {
        self.0
            .get(&["v1", "reseller", "subaccounts", id], &[])
            .await
    }

    pub async fn create_subaccount(
        &self,
        name: &str,
        external_id: &str,
        options: &RequestOptions,
    ) -> Result<Subaccount> {
        let body = json!({"name": name, "external_id": external_id});
        self.0
            .send(
                Method::POST,
                &["v1", "reseller", "subaccounts"],
                Some(&body),
                options,
            )
            .await
    }

    pub async fn update_subaccount(
        &self,
        id: &str,
        changes: &Value,
        options: &RequestOptions,
    ) -> Result<Subaccount> {
        self.0
            .send(
                Method::PATCH,
                &["v1", "reseller", "subaccounts", id],
                Some(changes),
                options,
            )
            .await
    }

    pub async fn keys(&self, id: &str) -> Result<Value> {
        self.0
            .get(&["v1", "reseller", "subaccounts", id, "api-keys"], &[])
            .await
    }

    pub async fn issue_key(
        &self,
        id: &str,
        name: &str,
        options: &RequestOptions,
    ) -> Result<IssuedKey> {
        self.0
            .send(
                Method::POST,
                &["v1", "reseller", "subaccounts", id, "api-keys"],
                Some(&json!({"name":name})),
                options,
            )
            .await
    }

    pub async fn revoke_key(
        &self,
        id: &str,
        key_id: &str,
        options: &RequestOptions,
    ) -> Result<Value> {
        self.0
            .send(
                Method::DELETE,
                &["v1", "reseller", "subaccounts", id, "api-keys", key_id],
                None,
                options,
            )
            .await
    }

    pub async fn deposit_addresses(&self, id: &str) -> Result<Value> {
        self.0
            .get(
                &["v1", "reseller", "subaccounts", id, "deposit-addresses"],
                &[],
            )
            .await
    }

    pub async fn provision_deposit_addresses(
        &self,
        id: &str,
        options: &RequestOptions,
    ) -> Result<Value> {
        self.0
            .send(
                Method::POST,
                &["v1", "reseller", "subaccounts", id, "deposit-addresses"],
                Some(&json!({})),
                options,
            )
            .await
    }

    pub async fn deposits(&self, id: &str, query: &[(&str, &str)]) -> Result<Value> {
        self.0
            .get(&["v1", "reseller", "subaccounts", id, "deposits"], query)
            .await
    }

    pub async fn usage(&self, id: &str, query: &[(&str, &str)]) -> Result<Value> {
        self.0
            .get(&["v1", "reseller", "subaccounts", id, "usage"], query)
            .await
    }

    pub async fn balance(&self) -> Result<Value> {
        self.0.get(&["v1", "reseller", "balance"], &[]).await
    }

    pub async fn earnings(&self, query: &[(&str, &str)]) -> Result<Value> {
        self.0.get(&["v1", "reseller", "earnings"], query).await
    }

    pub async fn pricing(&self) -> Result<Value> {
        self.0.get(&["v1", "reseller", "pricing"], &[]).await
    }

    pub async fn set_markup(&self, basis_points: u32, options: &RequestOptions) -> Result<Value> {
        self.0
            .send(
                Method::PUT,
                &["v1", "reseller", "pricing"],
                Some(&json!({"markup_bps":basis_points})),
                options,
            )
            .await
    }

    /// Owner-only pricing comparison, including wholesale rates.
    pub async fn pricing_models(&self, query: &[(&str, &str)]) -> Result<Value> {
        self.0
            .get(&["v1", "reseller", "pricing", "models"], query)
            .await
    }

    pub async fn pricing_services(&self) -> Result<Value> {
        self.0
            .get(&["v1", "reseller", "pricing", "services"], &[])
            .await
    }

    pub async fn withdrawal_policy(&self) -> Result<Value> {
        self.0
            .get(&["v1", "reseller", "withdrawal-policy"], &[])
            .await
    }

    pub async fn withdrawal_destinations(&self) -> Result<Value> {
        self.0
            .get(&["v1", "reseller", "withdrawal-destinations"], &[])
            .await
    }

    pub async fn withdrawals(&self) -> Result<Value> {
        self.0.get(&["v1", "reseller", "withdrawals"], &[]).await
    }

    pub async fn withdrawal(&self, id: &str) -> Result<Value> {
        self.0
            .get(&["v1", "reseller", "withdrawals", id], &[])
            .await
    }
}

/// Customer-scoped account, receipt and deposit resources.
pub struct CustomerAccount<'a>(&'a Client);

impl CustomerAccount<'_> {
    pub async fn balance(&self) -> Result<Balance> {
        self.0.get(&["v1", "account", "balance"], &[]).await
    }

    pub async fn usage(&self, query: &[(&str, &str)]) -> Result<Value> {
        self.0.get(&["v1", "account", "usage"], query).await
    }

    pub async fn receipt(&self, id: &str) -> Result<Receipt> {
        self.0.get(&["v1", "account", "receipts", id], &[]).await
    }

    pub async fn deposits(&self, query: &[(&str, &str)]) -> Result<Value> {
        self.0.get(&["v1", "account", "deposits"], query).await
    }

    pub async fn deposit_addresses(&self) -> Result<Value> {
        self.0
            .get(&["v1", "account", "deposit-addresses"], &[])
            .await
    }

    pub async fn provision_deposit_addresses(&self, options: &RequestOptions) -> Result<Value> {
        self.0
            .send(
                Method::POST,
                &["v1", "account", "deposit-addresses"],
                Some(&json!({})),
                options,
            )
            .await
    }

    pub async fn services(&self) -> Result<Value> {
        self.0.get(&["v1", "services"], &[]).await
    }

    pub async fn model_icon(&self, model: &str) -> Result<Response> {
        self.0
            .raw(
                Method::GET,
                &["v1", "assets", "models", model],
                None,
                &RequestOptions::default(),
            )
            .await
    }
}
