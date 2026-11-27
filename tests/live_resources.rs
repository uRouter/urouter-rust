use std::{env, error::Error};
use urouter_sdk::{Client, MediaKind};

/// Download an existing ready recording, verify its actual file format, and
/// compare the streamed byte count with the delivery metadata.
#[tokio::test]
#[ignore = "requires UROUTER_API_KEY and UROUTER_TEST_MUSIC_JOB_ID for a ready owned music job"]
async fn recover_owned_media_job() -> Result<(), Box<dyn Error>> {
    let id = env::var("UROUTER_TEST_MUSIC_JOB_ID")?;
    let client = Client::from_env()?;
    let job = client.media().job(MediaKind::Music, &id).await?;
    assert_eq!(job.id, id, "the API must recover the original job");
    assert_eq!(
        job.result_state, "ready",
        "the configured job must have a retrievable artifact"
    );
    let artifact = job
        .results
        .first()
        .ok_or("ready job omitted its artifacts")?;
    let mut response = client
        .media()
        .artifact(MediaKind::Music, &id, artifact.artifact_index)
        .await?;
    let content_type = response
        .headers()
        .get("content-type")
        .ok_or("missing content type")?
        .to_str()?;
    assert_eq!(
        content_type.split(';').next(),
        Some(artifact.content_type.as_str())
    );
    let mut prefix = Vec::with_capacity(12);
    let mut bytes = 0u64;
    while let Some(chunk) = response.chunk().await? {
        bytes += chunk.len() as u64;
        let keep = (12 - prefix.len()).min(chunk.len());
        prefix.extend_from_slice(&chunk[..keep]);
    }
    assert!(
        bytes > 0 && Some(bytes) == artifact.bytes,
        "streamed file length differs from job metadata"
    );
    let mpeg_sync = prefix.len() >= 2 && prefix[0] == 0xff && prefix[1] & 0xe0 == 0xe0;
    let signature_matches = match artifact.content_type.as_str() {
        "audio/mpeg" => prefix.starts_with(b"ID3") || mpeg_sync,
        "audio/aac" => {
            prefix.starts_with(b"ID3")
                || prefix.starts_with(b"ADIF")
                || (mpeg_sync && prefix[1] & 0xf6 == 0xf0)
        }
        "audio/mp4" => prefix.get(4..8) == Some(b"ftyp"),
        "audio/wav" => prefix.starts_with(b"RIFF") && prefix.get(8..12) == Some(b"WAVE"),
        "audio/flac" => prefix.starts_with(b"fLaC"),
        "audio/ogg" => prefix.starts_with(b"OggS"),
        _ => false,
    };
    assert!(
        signature_matches,
        "unexpected file signature for the declared audio format"
    );
    Ok(())
}

/// Verify the enrolled credential returns customer-formatted final rates.
#[tokio::test]
#[ignore = "requires UROUTER_RESELLER_KEY with pricing:read"]
async fn read_enrolled_customer_prices() -> Result<(), Box<dyn Error>> {
    let client = Client::new(env::var("UROUTER_RESELLER_KEY")?)?;
    let reseller = client.reseller();
    reseller.enrollment().await?;
    let catalog = reseller.catalog(&[("limit", "1")]).await?;
    let model = catalog.data.first().ok_or("enrolled catalog was empty")?;
    let detail = reseller.catalog_model(&model.id, &[]).await?;
    assert_eq!(detail["data"]["id"].as_str(), Some(model.id.as_str()));
    assert!(
        detail["data"].get("wholesale_rates").is_none(),
        "customer catalog disclosed owner pricing"
    );
    Ok(())
}
