# uRouter for Rust

An async Rust client for uRouter. Discover models and credit requirements, stream Responses, review local function calls, and recover the status of a request or media job. Enrolled reseller applications can also read customer prices, request exact-payload quotes, and provision scoped customers.

[Rust SDK guide](https://urouter.net/developer/sdk/rust) · [API reference](https://urouter.net/developer) · [Runnable examples](examples)

## Install

Use Rust 1.86 or newer. Pin the source release in your application's `Cargo.toml`.

```toml
[dependencies]
urouter-sdk = { git = "https://github.com/uRouter/urouter-rust", tag = "v0.1.0" }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

## Send a request

Set `UROUTER_API_KEY` on your server. Choose a text model from `cargo run --locked --example catalog` and set `UROUTER_MODEL` to its ID. Create and save one `UROUTER_OPERATION_ID` for this logical generation before sending it.

```rust
use std::env;
use urouter_sdk::{Client, RequestOptions, ResponseRequest};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Client::from_env()?;
    let mut turn = ResponseRequest::new(env::var("UROUTER_MODEL")?, "Explain DNS in one sentence.");
    turn.max_output_tokens = Some(96);
    let options = RequestOptions::default()
        .with_idempotency_key(env::var("UROUTER_OPERATION_ID")?);

    let reply = client.create_response(&turn, &options).await?;
    eprintln!("Request {:?}", reply.request_id);
    println!("{}", reply.value.output_text());
    Ok(())
}
```

`Client::public()` reads the public catalog without a key. `Client::new(key)` and `Client::from_env()` send requests to `https://api.urouter.net/v1`. For a trusted compatible gateway, use `Client::with_base_url("https://urouter.net/gateway", Some(key))`. Pass the origin and any proxy prefix. The SDK appends the API version.

## Stream and review tools

`stream_response` returns as soon as the HTTP stream opens. Save its `request_id` and read frames with `next_event().await?` or a `futures_core::Stream` consumer. Each frame contains its kind, optional delta, optional response snapshot, and remaining fields. Look for `response.completed`, `response.incomplete`, or `response.failed`. An early close yields an error carrying the request ID. [Streaming example](examples/stream.rs)

Use `function_tool` to declare a function and `response.function_calls()?` to inspect the completed calls. Your application chooses an allowed function, reviews each proposed argument object, and validates approved or edited arguments against its own schema. `ToolDecision::Cancel` ends review for the call. After executing locally, use `approved.output(result)` and `turn.continue_with(&response, outputs)?` to build the next request. This preserves call IDs, namespaces and assistant message phases. Submit the continuation with its own idempotency key. [Interactive approve, edit and cancel example](examples/tools.rs)

Responses are stateless by default. Set `turn.store = Some(true)` to retain the response for up to 24 hours. A saved response can be read with `retrieve_response` and removed with `delete_response`. The continuation helper uses `previous_response_id` when storage was enabled. Set `store` again to retain the new turn. For stateless requests it carries the original input and output history. [Responses API](https://urouter.net/assets/docs/responses.md)

## Prices and recovery

Read `client.models(&[("max_tokens", "96")]).await?` to see prices and holds for the selected parameters. Each model's `info().rates` contains decimal USD strings with explicit units. `required_credit` is optional. A missing amount means the hold is unavailable.

An enrolled customer's `client.quote(QuoteKind::Text(TextProtocol::Responses), &turn.payload(false)?, &options)` returns an expiring quote. Apply it using `options.with_price_quote(quote.id)` and submit the identical payload. For streaming, use `turn.payload(true)?` for the quote and `stream_response` for execution. The quote's maximum authorization and the settled charge are separate amounts. [Reseller API](https://urouter.net/assets/docs/resellers.md)

The SDK sends each generation once and disables transport retries and redirects. On `outcome_unknown`, a timeout, or an interrupted stream, save the error's `request_id()` when available and inspect `client.request_status(id).await?`. Read `state`, `financial_state`, `reserved_usd`, and `settled_usd` independently. An unresolved charge can still hold credit. A missing request ID or unavailable status leaves the outcome unknown. A saved response ID (`resp_…`) retrieves output. A transport request ID (`req_…`) retrieves billing and execution. [Errors and recovery](https://urouter.net/assets/docs/errors.md)

### Recover speech after an HTTP 409

Speech can finish and settle after the initial request returns `outcome_unknown`. Save both `error.request_id()` and `error.job_id()` when available. Read the job using the same client and `client.media().job(MediaKind::Speech, job_id).await?`. This builds the authorized GET path from the job ID and the configured origin. When `result_state` is `ready`, download a returned artifact index. The example below reads an existing job and writes the indicated artifact to a new file.

```sh
cargo run --locked --example media -- speech "$SPEECH_JOB_ID" "$ARTIFACT_INDEX" recovered-audio.mp3
```

Choose the extension for the artifact's content type. If only the request ID is available, use `request_status` to inspect billing and execution. [Speech recovery](https://urouter.net/assets/docs/speech.md)

## Other resources

| Client method | What it provides |
| --- | --- |
| `client.chat_completion` and `client.stream_chat_completion` | Chat Completions JSON and typed incremental chunks, including tool arguments, reasoning, finish reason and final usage |
| `client.media()` | Images and retained image results, speech audio and recovery, video and music job creation, status, cancellation and authenticated artifacts |
| `client.account()` | Managed customer balances, usage, receipts, deposits, deposit addresses and services |
| `client.reseller()` | Enrollment, final catalog prices, subaccounts, customer keys, deposits, pricing, settled earnings and withdrawal history |

For typed Chat Completions streaming, build a `ChatRequest`, set `stream_options = Some(ChatStreamOptions { include_usage: true })`, and iterate `stream.next_chunk().await?`. A final usage chunk can have zero choices. The SDK requires the explicit `[DONE]` terminator and surfaces error frames even after HTTP 200. This crate targets Responses and Chat Completions for text generation. Use the [Messages guide](https://urouter.net/assets/docs/messages.md) or [legacy Completions reference](https://urouter.net/assets/docs/chat.md) for the other text protocols.

Keep the reseller management key on the server. Use the customer's scoped key for inference. Video and music creation require a persisted idempotency key. Read the original job until its result is ready, then stream the returned artifact index with the same account's credential. The [media example](examples/media.rs) can save a ready artifact to a new file. The [reseller example](examples/reseller.rs) reads enrollment and final customer rates.

## Verify

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo package --locked
```

Offline tests use a loopback HTTP server and the versioned public contract fixtures. They exercise split function arguments, partial SSE lines and Unicode, early EOF, exact-quote binding, media settlement, and recovery after an ambiguous paid request.

The release checks exercise the live API with operator-owned test credentials. Configure an inexpensive tool-capable `UROUTER_TEST_MODEL` and funded `UROUTER_API_KEY`. The funded checks submit two Responses turns with output limited to 96 tokens each and one Chat Completion capped at 64. They verify both streaming protocols, check ledger settlement, read a saved response, and delete it. Set `UROUTER_LIVE_RUN_ID` to retain a recognizable operation identifier in your test logs. Investigate any ambiguous outcome using the logged IDs before starting another run.

```sh
cargo test --locked --test live funded_ -- --ignored --nocapture
```

Use `UROUTER_CUSTOMER_KEY` for the exact-payload quote, `UROUTER_RESELLER_KEY` for enrollment and final-price reads, and `UROUTER_TEST_MUSIC_JOB_ID` for a ready recording owned by the inference key. The media check downloads the existing recording and verifies its byte count and file signature. Run the full live matrix before a release.

```sh
cargo test --locked --test live --test live_resources -- --ignored --nocapture
```

## License

[MIT](LICENSE)
