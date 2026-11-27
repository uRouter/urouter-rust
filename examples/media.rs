//! Read an existing media job. To download one ready artifact, provide its index
//! and a fresh destination path. The example never generates or cancels a job.
use std::{env, error::Error, fs::OpenOptions, io::Write};
use urouter_sdk::{Client, MediaKind};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let kind = match args.next().as_deref() {
        Some("video") => MediaKind::Video,
        Some("music") => MediaKind::Music,
        Some("speech") => MediaKind::Speech,
        _ => {
            return Err(
                "usage: media <video|music|speech> <job_id> [artifact_index output_file]".into(),
            );
        }
    };
    let job_id = args.next().ok_or("missing job ID")?;
    let download = match (args.next(), args.next(), args.next()) {
        (None, None, None) => None,
        (Some(index), Some(path), None) => Some((index.parse::<u32>()?, path)),
        _ => return Err("supply both the artifact index and the output path".into()),
    };
    let client = Client::from_env()?;
    let job = client.media().job(kind, &job_id).await?;
    println!(
        "{}  execution={}  billing={}  delivery={}",
        job.id, job.status, job.financial_state, job.result_state
    );
    if let Some((index, path)) = download {
        if job.result_state != "ready" || !job.results.iter().any(|a| a.artifact_index == index) {
            return Err("this job does not have that artifact ready to download".into());
        }
        let mut response = client.media().artifact(kind, &job.id, index).await?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        while let Some(chunk) = response.chunk().await? {
            output.write_all(&chunk)?;
        }
        println!("Saved {path}");
    }
    Ok(())
}
