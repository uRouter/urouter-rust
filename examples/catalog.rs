use urouter_sdk::{Client, Result};

#[tokio::main]
async fn main() -> Result<()> {
    let catalog = Client::public()?.models(&[("max_tokens", "256")]).await?;
    println!(
        "Catalog {} (stale = {})",
        catalog.catalog.version, catalog.catalog.stale
    );
    for model in &catalog.data {
        let info = model.info();
        if info.text_available == Some(true) {
            let hold = info
                .required_credit
                .as_ref()
                .map(|r| r.usd.as_str())
                .unwrap_or("unavailable");
            println!("{}  hold (USD): {hold}", model.id);
            for (dimension, rate) in &info.rates {
                println!("  {dimension}: {} USD / {}", rate.usd, rate.unit);
            }
        }
    }
    Ok(())
}
