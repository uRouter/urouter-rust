//! The same API returns a flat, final-price catalog for a managed customer.
//! Exercise selection, quote and execution as one client flow.
use std::sync::{Arc, Mutex};

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use serde_json::{Value, json};
use urouter_sdk::{Client, QuoteKind, RequestOptions, TextProtocol};

const FINAL_RATE: &str = "0.000000027362485001";
const QUOTE_ID: &str = "10000000-0000-4000-8000-000000000001";
type Quoted = Arc<Mutex<Option<Value>>>;

async fn customer_catalog() -> Json<Value> {
    Json(json!({
        "object": "list", "catalog": {"version": "example", "stale": false}, "next_cursor": null,
        "data": [{"object": "model", "id": "example-text", "name": "Example", "availability": "available",
            "rates": {"input_token": {"usd": FINAL_RATE, "unit": "token"}},
            "minimum_credit": null, "quote_required": true}]
    }))
}

async fn quote(
    State(quoted): State<Quoted>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    if headers.get("authorization").and_then(|h| h.to_str().ok()) != Some("Bearer example-customer")
        || body["kind"] != "text"
        || body["protocol"] != "chat_completions"
        || !body["payload"].is_object()
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    *quoted.lock().unwrap() = Some(body["payload"].clone());
    Ok(Json(
        json!({"id":QUOTE_ID,"kind":"text","model":body["payload"]["model"],
        "maximum_authorization_usd":"0.000143020000000001","expires_at":"2031-01-01T00:00:00Z","currency":"USD"}),
    ))
}

async fn execute(
    State(quoted): State<Quoted>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    if headers.get("x-price-quote").and_then(|h| h.to_str().ok()) != Some(QUOTE_ID)
        || headers.get("idempotency-key").and_then(|h| h.to_str().ok()) != Some("example-action")
        || quoted.lock().unwrap().as_ref() != Some(&body)
    {
        return Err(StatusCode::CONFLICT);
    }
    Ok(Json(json!({"choices":[{"message":{"content":"Hello."}}]})))
}

#[tokio::test]
async fn use_final_customer_price_and_submit_exact_quoted_payload() {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new()
        .route("/v1/models", get(customer_catalog))
        .route("/v1/quotes", post(quote))
        .route("/v1/chat/completions", post(execute))
        .with_state(Quoted::default());
    let server = tokio::spawn(async { axum::serve(listener, router).await.unwrap() });

    let customer = Client::with_base_url(&origin, Some("example-customer")).unwrap();
    let catalog = customer.models(&[]).await.unwrap();
    let model = &catalog.data[0];
    let rate = &model.info().rates["input_token"];
    assert_eq!((&*rate.usd, &*rate.unit), (FINAL_RATE, "token"));
    assert!(model.info().minimum_credit.is_none());
    let body =
        json!({"model":model.id,"messages":[{"role":"user","content":"Hello"}],"max_tokens":8});
    let quote = customer
        .quote(
            QuoteKind::Text(TextProtocol::ChatCompletions),
            &body,
            &RequestOptions::default(),
        )
        .await
        .unwrap();
    let options = RequestOptions::default()
        .with_idempotency_key("example-action")
        .with_price_quote(&quote.id);
    let response = customer.chat_completion(&body, &options).await.unwrap();
    assert_eq!(response.value["choices"][0]["message"]["content"], "Hello.");
    server.abort();
}
