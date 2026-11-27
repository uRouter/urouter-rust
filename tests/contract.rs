use std::{
    collections::VecDeque,
    convert::Infallible,
    sync::{Arc, Mutex},
};

use axum::{
    Router,
    body::{Body, Bytes, to_bytes},
    extract::{Request, State},
    http::Response as HttpResponse,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use urouter_sdk::{
    Client, Error, JobKind, MediaKind, RequestOptions, ResponseRequest, ToolDecision,
};

fn exchanges(name: &str) -> Vec<Value> {
    let fixture: Value =
        serde_json::from_str(include_str!("../contract/v1/scenarios.json")).unwrap();
    fixture["scenarios"][name].as_array().unwrap().clone()
}

struct Server {
    client: Client,
    remaining: Arc<Mutex<VecDeque<Value>>>,
}

impl Server {
    async fn start(exchanges: Vec<Value>) -> Self {
        let remaining = Arc::new(Mutex::new(VecDeque::from(exchanges)));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(serve).with_state(remaining.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            client: Client::with_base_url(&origin, Some("local-test-key")).unwrap(),
            remaining,
        }
    }

    fn done(&self) {
        assert!(
            self.remaining.lock().unwrap().is_empty(),
            "unused contract exchanges"
        );
    }
}

async fn serve(
    State(queue): State<Arc<Mutex<VecDeque<Value>>>>,
    request: Request,
) -> HttpResponse<Body> {
    let step = queue
        .lock()
        .unwrap()
        .pop_front()
        .expect("unexpected HTTP request");
    let expected = &step["request"];
    assert_eq!(
        request.method().as_str(),
        expected["method"].as_str().unwrap()
    );
    assert_eq!(
        request.uri().to_string(),
        expected["path"].as_str().unwrap()
    );
    assert_eq!(request.headers()["authorization"], "Bearer local-test-key");
    if let Some(headers) = expected["headers"].as_object() {
        for (k, v) in headers {
            assert_eq!(request.headers()[k], v.as_str().unwrap());
        }
    }
    let bytes = to_bytes(request.into_body(), 1024 * 1024).await.unwrap();
    if let Some(body) = expected.get("json") {
        assert_eq!(&serde_json::from_slice::<Value>(&bytes).unwrap(), body);
    } else {
        assert!(bytes.is_empty());
    }
    let response = &step["response"];
    let mut builder = HttpResponse::builder().status(response["status"].as_u64().unwrap() as u16);
    if let Some(headers) = response["headers"].as_object() {
        for (k, v) in headers {
            builder = builder.header(k, v.as_str().unwrap());
        }
    }
    let body = if let Some(sse) = response["sse"].as_str() {
        // Send CRLF and short byte chunks so a multi-byte code point or a line
        // ending can straddle adjacent frames at the HTTP transport layer.
        let crlf = sse.replace('\n', "\r\n");
        let frames: Vec<_> = crlf
            .as_bytes()
            .chunks(3)
            .map(|b| Ok::<_, Infallible>(Bytes::copy_from_slice(b)))
            .collect();
        Body::from_stream(futures_util::stream::iter(frames))
    } else {
        Body::from(serde_json::to_vec(&response["json"]).unwrap())
    };
    builder.body(body).unwrap()
}

fn key(value: &str) -> RequestOptions {
    RequestOptions::default().with_idempotency_key(value)
}

#[tokio::test]
async fn catalog_preserves_decimal_rates_and_unavailable_hold() {
    let server = Server::start(exchanges("catalog")).await;
    let catalog = server.client.models(&[("max_tokens", "64")]).await.unwrap();
    assert_eq!(
        catalog.data[0].info().rates["input_token"].usd,
        "0.000000123456789012"
    );
    assert_eq!(
        catalog.data[0]
            .info()
            .required_credit
            .as_ref()
            .unwrap()
            .output_tokens,
        Some(64)
    );
    assert!(catalog.data[1].info().required_credit.is_none());
    server.done();
}

#[tokio::test]
async fn stream_a_function_call_and_return_its_reviewed_output() {
    let steps = exchanges("responses_tool");
    let mut turn: ResponseRequest =
        serde_json::from_value(steps[0]["request"]["json"].clone()).unwrap();
    turn.extra.remove("stream");
    let server = Server::start(steps).await;
    let mut stream = server
        .client
        .stream_response(&turn, &key("example-price-lookup"))
        .await
        .unwrap();
    let mut arguments = String::new();
    let mut terminal = None;
    while let Some(event) = stream.next_event().await.unwrap() {
        if event.kind == "response.function_call_arguments.delta" {
            arguments.push_str(&event.delta.unwrap());
        } else if event.is_terminal() {
            terminal = event.response;
        }
    }
    let response = terminal.unwrap();
    let calls = response.function_calls().unwrap();
    let call = &calls[0];
    assert_eq!(call.arguments, arguments);
    assert!(call.review(ToolDecision::Cancel).unwrap().is_none());
    let approved = call.review(ToolDecision::Approve).unwrap().unwrap();
    assert_eq!(approved.arguments["item"], "café");
    let edited = call
        .review(ToolDecision::Edit(json!({"item":"tea"})))
        .unwrap()
        .unwrap();
    assert_eq!(edited.arguments["item"], "tea");
    assert_eq!(edited.call_id, approved.call_id);
    let mut followup = turn
        .continue_with(
            &response,
            vec![approved.output(r#"{"currency":"USD","price":"2.40"}"#)],
        )
        .unwrap();
    followup.tools.clear();
    followup.store = None;
    let answer = server
        .client
        .create_response(&followup, &key("example-price-answer"))
        .await
        .unwrap();
    assert_eq!(answer.value.output_text(), "The café costs $2.40.");
    server.done();
}

#[tokio::test]
async fn settled_media_is_recovered_by_job_id() {
    let steps = exchanges("media");
    let payload = steps[0]["request"]["json"].clone();
    let server = Server::start(steps).await;
    let media = server.client.media();
    let created = media
        .create_job(JobKind::Video, &payload, &key("example-kite-video"))
        .await
        .unwrap();
    let pending = media.job(MediaKind::Video, &created.id).await.unwrap();
    assert_eq!(pending.status, "succeeded");
    assert!(pending.settled_usd.is_none() && pending.results.is_empty());
    let ready = media.job(MediaKind::Video, &created.id).await.unwrap();
    assert_eq!(ready.result_state, "ready");
    assert_eq!(ready.settled_usd.as_deref(), Some("0.0375"));
    assert_eq!(ready.results[0].content_type, "video/mp4");
    server.done();
}

#[tokio::test]
async fn recover_an_uncertain_charge_without_replaying_generation() {
    let steps = exchanges("billing_recovery");
    let payload = steps[0]["request"]["json"].clone();
    let server = Server::start(steps).await;
    let err = server
        .client
        .chat_completion(&payload, &key("example-greeting"))
        .await
        .unwrap_err();
    assert!(matches!(&err, Error::Api {status:409,code,..} if code == "outcome_unknown"));
    let status = server
        .client
        .request_status(err.request_id().unwrap())
        .await
        .unwrap();
    assert_eq!(status.state, "outcome_unknown");
    assert_eq!(status.financial_state, "held");
    assert!(status.settled_usd.is_none());
    server.done();
}

#[tokio::test]
async fn premature_eof_after_text_is_recoverable_but_incomplete() {
    let steps = vec![json!({
        "request":{"method":"POST","path":"/v1/responses","json":{"model":"model","input":"hello","stream":true}},
        "response":{"status":200,"headers":{"content-type":"text/event-stream","x-request-id":"req_example"},
            "sse":"\u{FEFF}: heartbeat\n\ndata: {\"type\":\n data: bad\ndata: \"response.output_text.delta\",\"delta\":\"café\"}\n\n"}
    })];
    let server = Server::start(steps).await;
    let mut stream = server
        .client
        .stream_response(
            &ResponseRequest::new("model", "hello"),
            &RequestOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(
        stream.next_event().await.unwrap().unwrap().delta.as_deref(),
        Some("café")
    );
    let err = stream.next_event().await.unwrap_err();
    assert!(matches!(err, Error::Interrupted { .. }));
    assert_eq!(err.request_id(), Some("req_example"));
    assert!(stream.next_event().await.unwrap().is_none());
    server.done();
}

#[test]
fn stateless_continuation_keeps_commentary_and_correlated_results() {
    // A message preamble and two concurrent tool calls form one assistant turn.
    let mut original = ResponseRequest::new("model", "Compare tea and coffee");
    original.tool_choice = Some(json!("required"));
    let items = json!([
        {"type":"message","phase":"commentary","role":"assistant","content":[{"type":"output_text","text":"Looking up both prices."}]},
        {"type":"function_call","namespace":"shop","name":"price","call_id":"tea","arguments":"{\"item\":\"tea\"}"},
        {"type":"function_call","namespace":"shop","name":"price","call_id":"coffee","arguments":"{\"item\":\"coffee\"}"}
    ]);
    let reply: urouter_sdk::Response = serde_json::from_value(json!({
        "id":"resp_demo","status":"completed","output":items
    }))
    .unwrap();
    let calls = reply.function_calls().unwrap();
    let results = calls
        .iter()
        .rev()
        .map(|call| {
            let approved = call.review(ToolDecision::Approve).unwrap().unwrap();
            assert_eq!(approved.namespace.as_deref(), Some("shop"));
            approved.output(if approved.arguments["item"] == "tea" {
                "2.10"
            } else {
                "2.90"
            })
        })
        .collect();
    let next = original.continue_with(&reply, results).unwrap();
    assert!(next.previous_response_id.is_none() && next.tool_choice.is_none());
    assert_eq!(
        next.input[0],
        json!({"role":"user","content":"Compare tea and coffee"})
    );
    assert_eq!(
        &next.input.as_array().unwrap()[1..4],
        items.as_array().unwrap()
    );
    assert_eq!(
        next.input[4],
        json!({"type":"function_call_output","call_id":"coffee","output":"2.90"})
    );
    assert_eq!(next.input[5]["call_id"], "tea");
}

#[tokio::test]
async fn a_redirect_does_not_reissue_a_paid_request() {
    let server = Server::start(vec![json!({
        "request":{"method":"POST","path":"/v1/responses","json":{"model":"model","input":"hello"}},
        "response":{"status":307,"headers":{"location":"/v1/responses","x-request-id":"req_redirect"}}
    })]).await;
    let err = server
        .client
        .create_response(
            &ResponseRequest::new("model", "hello"),
            &RequestOptions::default(),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, Error::Api {status:307,headers,..} if headers.location.as_deref() == Some("/v1/responses"))
    );
    assert_eq!(err.request_id(), Some("req_redirect"));
    server.done();
}

#[tokio::test]
async fn chat_stream_distinguishes_usage_trailer_error_and_disconnect() {
    let turn = urouter_sdk::ChatRequest::new("model", "hello");
    let payload =
        json!({"model":"model","messages":[{"role":"user","content":"hello"}],"stream":true});
    let content = json!({"id":"chatcmpl_test","model":"model","choices":[{"index":0,
        "delta":{"reasoning_content":"consider","content":"ok"},"finish_reason":"stop"}]});
    let usage = json!({"id":"chatcmpl_test","model":"model","choices":[],
        "usage":{"prompt_tokens":4,"completion_tokens":2,"total_tokens":6}});
    let failed = json!({"error":{"code":"outcome_unknown","message":"Read status"}});
    let steps = [
        format!("data: {content}\n\ndata: {usage}\n\ndata: [DONE]\n\n"),
        format!("data: {content}\n\ndata: {failed}\n\ndata: [DONE]\n\n"),
        format!("data: {content}\n\n"),
    ].into_iter().map(|sse| json!({
        "request":{"method":"POST","path":"/v1/chat/completions","json":payload},
        "response":{"status":200,"headers":{"content-type":"text/event-stream","x-request-id":"req_chat"},"sse":sse}
    })).collect();
    let server = Server::start(steps).await;
    let options = RequestOptions::default();
    let mut stream = server
        .client
        .stream_chat_completion(&turn, &options)
        .await
        .unwrap();
    let first = stream.next_chunk().await.unwrap().unwrap();
    assert_eq!(
        first.choices[0].delta.reasoning_content.as_deref(),
        Some("consider")
    );
    assert_eq!(first.choices[0].delta.content.as_deref(), Some("ok"));
    assert_eq!(
        stream
            .next_chunk()
            .await
            .unwrap()
            .unwrap()
            .usage
            .unwrap()
            .total_tokens,
        6
    );
    assert!(stream.next_chunk().await.unwrap().is_none());

    let mut stream = server
        .client
        .stream_chat_completion(&turn, &options)
        .await
        .unwrap();
    stream.next_chunk().await.unwrap().unwrap();
    let failure = stream.next_chunk().await.unwrap_err();
    assert!(matches!(&failure, Error::StreamFailure {code,..} if code == "outcome_unknown"));
    assert_eq!(failure.request_id(), Some("req_chat"));

    let mut stream = server
        .client
        .stream_chat_completion(&turn, &options)
        .await
        .unwrap();
    stream.next_chunk().await.unwrap().unwrap();
    assert!(matches!(
        stream.next_chunk().await,
        Err(Error::Interrupted { .. })
    ));
    server.done();
}

#[tokio::test]
async fn recover_charged_speech_from_json_error_headers() {
    let job = "job_00000000000040008000000000000007";
    let request_id = "req_00000000000040008000000000000007";
    let location = "https://elsewhere.invalid/audio";
    let payload =
        json!({"model":"example-speech","voice":"demo","input":"Hello","response_format":"mp3"});
    for id_header in ["X-uRouter-Job-ID", "X-Job-ID"] {
        let server = Server::start(vec![
            json!({
                "request":{"method":"POST","path":"/v1/audio/speech","headers":{"Idempotency-Key":"original-speech"},"json":payload},
                "response":{"status":409,"headers":{"content-type":"application/json",
                    "x-request-id":request_id, (id_header):job,"Location":location},
                    "json":{"error":{"code":"outcome_unknown","message":"Inspect the original operation."}}}
            }),
            json!({
                "request":{"method":"GET","path":format!("/v1/audio/speech/jobs/{job}")},
                "response":{"status":200,"headers":{"content-type":"application/json"},
                    "json":{"id":job,"kind":"speech","model":"example-speech","status":"succeeded",
                        "financial_state":"settled","settled_usd":"0.00125","reserved_usd":"0",
                        "cancel_requested":false,"result_state":"ready","results":[{"artifact_index":0,
                            "content_type":"audio/mpeg","download_path":format!("/v1/audio/speech/jobs/{job}/artifacts/0")}]}}
            }),
        ]).await;
        let media = server.client.media();
        let err = media
            .speech(&payload, &key("original-speech"))
            .await
            .unwrap_err();
        assert_eq!(err.request_id(), Some(request_id));
        assert!(matches!(&err, Error::Api { status:409, code, headers, .. }
            if code == "outcome_unknown" && headers.location.as_deref() == Some(location)));
        let recovered = media
            .job(
                MediaKind::Speech,
                err.job_id().expect("missing recovery ID"),
            )
            .await
            .unwrap();
        assert_eq!(recovered.id, job);
        assert_eq!(recovered.settled_usd.as_deref(), Some("0.00125"));
        assert_eq!(recovered.result_state, "ready");
        assert_eq!(recovered.results[0].content_type, "audio/mpeg");
        server.done();
    }
}
