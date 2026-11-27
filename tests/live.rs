//! Release checks against the configured production account. Each generation
//! below is submitted exactly once. Status reads never start more work.
use std::{
    env,
    error::Error as StdError,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::json;
use urouter_sdk::{
    Client, Error, QuoteKind, RequestOptions, ResponseRequest, TextProtocol, ToolDecision,
    function_tool,
};

type TestResult = std::result::Result<(), Box<dyn StdError>>;

async fn check_settlement(client: &Client, id: &str) -> TestResult {
    // The stream can finish before the billing worker posts the receipt.
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        let status = client.request_status(id).await?;
        if status.state == "succeeded" && status.financial_state == "settled" {
            let amount = status
                .settled_usd
                .ok_or("Settled request omitted its amount")?;
            eprintln!("request {id}: {amount} USD settled");
            return Ok(());
        }
        if Instant::now() >= deadline || matches!(status.state.as_str(), "rejected" | "failed") {
            return Err(format!("Request {id} ended verification with execution {} and billing {}; inspect the original request", status.state, status.financial_state).into());
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

#[tokio::test]
#[ignore = "release check: two paid turns using UROUTER_API_KEY and UROUTER_TEST_MODEL"]
async fn funded_responses_round_trip() -> TestResult {
    let client = Client::from_env()?;
    let model = env::var("UROUTER_TEST_MODEL")?;
    let catalog = client.models(&[("max_tokens", "96")]).await?;
    let entry = catalog
        .data
        .iter()
        .find(|m| m.id == model)
        .ok_or("Selected model is absent")?;
    let hold = entry
        .info()
        .required_credit
        .as_ref()
        .ok_or("Selected model has no published credit requirement")?;
    assert!(!catalog.catalog.stale);
    eprintln!(
        "Selected {model}; published required credit {} USD",
        hold.usd
    );

    let run = env::var("UROUTER_LIVE_RUN_ID").unwrap_or_else(|_| {
        format!(
            "{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )
    });
    let options = |turn: &str| {
        let key = format!("urouter-rust-{run}-{turn}");
        eprintln!("Idempotency-Key {key}");
        RequestOptions::default().with_idempotency_key(key)
    };

    let mut prompt = ResponseRequest::new(
        model,
        "Call lookup_color for item kite, then answer using its color.",
    );
    prompt.max_output_tokens = Some(96);
    prompt.store = Some(true);
    prompt.tools.push(function_tool(
        "lookup_color",
        "Look up the color of the test kite",
        json!({
            "type":"object","properties":{"item":{"type":"string","enum":["kite"]}},
            "required":["item"],"additionalProperties":false
        }),
    ));
    prompt.tool_choice = Some(json!({"type":"function","name":"lookup_color"}));
    let mut stream = client.stream_response(&prompt, &options("lookup")).await?;
    let id = stream
        .request_id
        .clone()
        .ok_or("Stream lacks x-request-id")?;
    eprintln!("stream request {id}");
    let mut opened = false;
    let mut terminal = None;
    while let Some(event) = stream.next_event().await? {
        opened |= event.kind == "response.created";
        if event.is_terminal() {
            terminal = event.response;
        }
    }
    assert!(opened);
    let response = terminal.ok_or("Stream lacks a terminal response")?;
    assert_eq!(response.status, "completed");
    let saved = client.retrieve_response(&response.id).await?;
    assert_eq!(saved.output, response.output);
    check_settlement(&client, &id).await?;

    let calls = saved.function_calls()?;
    let [call] = calls.as_slice() else {
        return Err("Expected one function call".into());
    };
    assert_eq!(call.name, "lookup_color");
    assert!(call.namespace.is_none());
    let approved = call
        .review(ToolDecision::Approve)?
        .ok_or("Expected approval")?;
    assert_eq!(approved.arguments, json!({"item":"kite"}));
    let mut next = prompt.continue_with(&saved, vec![approved.output("violet")])?;
    next.store = None;
    next.tools.clear();
    let answer = client.create_response(&next, &options("answer")).await?;
    let followup_id = answer
        .request_id
        .as_deref()
        .ok_or("Missing follow-up request ID")?;
    eprintln!("follow-up request {followup_id}");
    assert_eq!(answer.value.status, "completed");
    assert!(answer.value.output_text().to_lowercase().contains("violet"));
    check_settlement(&client, followup_id).await?;
    assert!(client.delete_response(&saved.id).await?.deleted);
    assert!(matches!(
        client.retrieve_response(&saved.id).await,
        Err(Error::Api { status: 404, .. })
    ));
    Ok(())
}

#[tokio::test]
#[ignore = "read-only quote for an enrolled reseller customer"]
async fn customer_quote() -> TestResult {
    let client = Client::new(env::var("UROUTER_CUSTOMER_KEY")?)?;
    let mut prompt = ResponseRequest::new(env::var("UROUTER_TEST_MODEL")?, "Say hello.");
    prompt.max_output_tokens = Some(32);
    let quote = client
        .quote(
            QuoteKind::Text(TextProtocol::Responses),
            &prompt.payload(false)?,
            &RequestOptions::default(),
        )
        .await?;
    assert_eq!(quote.model, prompt.model);
    assert!(
        !quote.id.is_empty()
            && !quote.expires_at.is_empty()
            && !quote.maximum_authorization_usd.is_empty()
    );
    Ok(())
}

#[tokio::test]
#[ignore = "release check: one paid streamed Chat Completion using UROUTER_API_KEY and UROUTER_TEST_MODEL"]
async fn funded_chat_stream() -> TestResult {
    let client = Client::from_env()?;
    let mut request =
        urouter_sdk::ChatRequest::new(env::var("UROUTER_TEST_MODEL")?, "Name one color.");
    request.max_tokens = Some(64);
    request.stream_options = Some(urouter_sdk::ChatStreamOptions {
        include_usage: true,
    });
    let run = env::var("UROUTER_LIVE_RUN_ID").unwrap_or_else(|_| {
        format!(
            "{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )
    });
    let key = format!("urouter-rust-{run}-chat");
    eprintln!("Idempotency-Key {key}");
    let mut stream = client
        .stream_chat_completion(
            &request,
            &RequestOptions::default().with_idempotency_key(key),
        )
        .await?;
    let id = stream
        .request_id
        .clone()
        .ok_or("Chat stream lacks request ID")?;
    eprintln!("chat request {id}");
    let mut output = String::new();
    let mut finish = None;
    let mut usage = None;
    while let Some(chunk) = stream.next_chunk().await? {
        for choice in chunk.choices {
            if let Some(text) = choice.delta.content {
                output.push_str(&text);
            }
            if choice.finish_reason.is_some() {
                finish = choice.finish_reason;
            }
        }
        if chunk.usage.is_some() {
            usage = chunk.usage;
        }
    }
    assert!(!output.trim().is_empty());
    assert_eq!(finish.as_deref(), Some("stop"));
    assert!(usage.is_some_and(|u| u.total_tokens > 0));
    check_settlement(&client, &id).await
}
