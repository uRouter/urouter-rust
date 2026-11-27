//! Ask the model for a local price lookup. The operator can change or reject
//! the requested item before the program reads its local price table.
use std::{
    env,
    io::{self, Write},
};

use serde::Deserialize;
use serde_json::json;
use urouter_sdk::{Client, RequestOptions, ResponseRequest, ToolDecision, function_tool};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lookup {
    item: String,
}

fn prompt(message: &str) -> io::Result<String> {
    print!("{message} ");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_owned())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let client = Client::from_env()?;
    let model = env::var("UROUTER_MODEL")?;
    let run = env::var("UROUTER_OPERATION_ID")?;
    let options = |turn| RequestOptions::default().with_idempotency_key(format!("{run}-{turn}"));
    let mut turn = ResponseRequest::new(model, "Use lookup_price to find the price of a notebook.");
    turn.max_output_tokens = Some(128);
    turn.tools.push(function_tool(
        "lookup_price",
        "Look up a notebook or pencil",
        json!({
            "type":"object","properties":{"item":{"type":"string","enum":["notebook","pencil"]}},
            "required":["item"],"additionalProperties":false
        }),
    ));
    turn.tool_choice = Some(json!({"type":"function","name":"lookup_price"}));
    let first = client.create_response(&turn, &options("lookup")).await?;
    eprintln!("Lookup request {:?}", first.request_id);
    let calls = first.value.function_calls()?;
    let [call] = calls.as_slice() else {
        return Err("Expected one completed function call".into());
    };
    if call.name != "lookup_price" || call.namespace.is_some() {
        return Err("Unrecognized tool".into());
    }
    println!("lookup_price requested {:?}", call.arguments);
    let decision = match prompt("Approve, edit or cancel? [a/e/c]")?.as_str() {
        "a" => ToolDecision::Approve,
        "e" => ToolDecision::Edit(json!({"item": prompt("Item [notebook/pencil]")?})),
        _ => ToolDecision::Cancel,
    };
    let Some(call) = call.review(decision)? else {
        println!("Cancelled.");
        return Ok(());
    };
    let args: Lookup = serde_json::from_value(call.arguments.clone())?;
    let price = match args.item.as_str() {
        "notebook" => "3.50",
        "pencil" => "0.75",
        _ => return Err("Unknown item".into()),
    };
    let output = call.output(json!({"item":args.item,"price":price,"currency":"USD"}).to_string());
    let mut next = turn.continue_with(&first.value, vec![output])?;
    next.tools.clear();
    let answer = client.create_response(&next, &options("answer")).await?;
    println!("{}", answer.value.output_text());
    Ok(())
}
