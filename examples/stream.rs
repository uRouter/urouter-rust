use std::{
    env,
    io::{self, Write},
};
use urouter_sdk::{Client, RequestOptions, ResponseRequest};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Client::from_env()?;
    let mut turn = ResponseRequest::new(env::var("UROUTER_MODEL")?, "Explain DNS in one sentence.");
    turn.max_output_tokens = Some(96);
    let options = RequestOptions::default().with_idempotency_key(env::var("UROUTER_OPERATION_ID")?);
    let mut stream = client.stream_response(&turn, &options).await?;
    eprintln!("Request {:?}", stream.request_id);
    while let Some(event) = stream.next_event().await? {
        match event.kind.as_str() {
            "response.output_text.delta" => {
                print!("{}", event.delta.as_deref().unwrap_or_default());
                io::stdout().flush()?;
            }
            "response.completed" => println!(),
            "error" | "response.failed" | "response.incomplete" => {
                return Err(
                    format!("{}; inspect request {:?}", event.kind, stream.request_id).into(),
                );
            }
            _ => {}
        }
    }
    Ok(())
}
