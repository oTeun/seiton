//! Dev tool: run every read query against the live AniList API once and report errors
//! (catches GraphQL schema drift). `cargo run -p seiton-sync --example live_check`

use seiton_anilist::{AiringQuery, Client, ClientConfig, SearchParams, UserRef};
use seiton_core::AnimeId;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let c = Client::new(ClientConfig::default()).expect("client");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    match c.media_details(AnimeId(154587)).await {
        Ok(d) => println!(
            "details ok: {} ({} links)",
            d.anime.title_safe(),
            d.external_links.len()
        ),
        Err(e) => println!("details FAILED: {e}"),
    }
    match c
        .search(&SearchParams {
            text: Some("frieren".into()),
            ..Default::default()
        })
        .await
    {
        Ok(p) => println!("search ok: {} results", p.items.len()),
        Err(e) => println!("search FAILED: {e}"),
    }
    let q = AiringQuery {
        from: Some(now),
        to: Some(now + 86_400),
        with_media: true,
        ..Default::default()
    };
    match c.airing_schedule_all(&q, 2).await {
        Ok(v) => println!("airing ok: {} entries", v.len()),
        Err(e) => println!("airing FAILED: {e}"),
    }
    match c.viewer().await {
        Ok(v) => println!("viewer unexpectedly ok: {}", v.name),
        Err(e) => println!("viewer without token (expected error): {e}"),
    }
    match c.fetch_list(&UserRef::Name("AniList".into())).await {
        Ok(v) => println!("public list query ok: {} items", v.len()),
        Err(e) => println!("public list: {e}"),
    }
}
