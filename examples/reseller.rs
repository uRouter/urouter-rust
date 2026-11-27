//! Read enrollment and a page of final customer catalog prices with a server-side credential.
use std::{env, error::Error};
use urouter_sdk::Client;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let client = Client::new(env::var("UROUTER_RESELLER_KEY")?)?;
    let reseller = client.reseller();
    let workspace = reseller.enrollment().await?;
    let page = reseller
        .catalog(&[("kind", "text"), ("limit", "10")])
        .await?;
    println!("Workspace {} ({})", workspace.id, workspace.status);
    for model in &page.data {
        let info = model.info();
        println!("{} ({})", model.id, info.availability);
        for (dimension, price) in &info.rates {
            println!("  {dimension}: {} USD / {}", price.usd, price.unit);
        }
    }
    if let Some(cursor) = page.next_cursor {
        println!("Use this as the next page's after parameter: {cursor}");
    }
    Ok(())
}
