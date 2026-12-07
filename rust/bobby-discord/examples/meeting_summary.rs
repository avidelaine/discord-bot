//! Writes a meeting's summary again from its transcript (after a failed summary, or with a better prompt), and
//! optionally sends it by DM with the files attached, through the same code as the end of a meeting.
//!
//! cargo run -p bobby-discord --example meeting_summary -- <_meetings/<date> folder> [--dm <user id> <.env path>]
//! llama-server must be running (LLM_URL, default http://127.0.0.1:8080).

use bobby_discord::meeting::{write_summary, Line};
use std::path::PathBuf;
use std::time::Duration;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = PathBuf::from(args.get(1).expect("meeting folder"));
    let lines: Vec<Line> = serde_json::from_str(&std::fs::read_to_string(dir.join("transcript.json")).expect("transcript.json")).expect("transcript JSON");
    // The folder name is the start: 2026-12-07_14h41 -> 07/12/2026 14h41.
    let name = dir.file_name().unwrap().to_string_lossy().to_string();
    let title = match (name.get(0..4), name.get(5..7), name.get(8..10), name.get(11..16)) {
        (Some(y), Some(m), Some(d), Some(t)) => format!("{d}/{m}/{y} {t}"),
        _ => name.clone(),
    };
    let duration = lines.iter().map(|l| l.end).fold(0.0, f64::max);
    let llm = bobby_infer::HttpLlm::with_timeout(&std::env::var("LLM_URL").unwrap_or_else(|_| "http://127.0.0.1:8080".into()), Duration::from_secs(120));
    let (summary, md, ms) = write_summary(&dir, &title, &lines, duration, &llm, "Qwen3-4B, local").await;
    println!("{md}\n[summary] {} lines, {ms} ms, {}", lines.len(), if summary.is_ok() { "ok" } else { "failed" });
    if let (Some("--dm"), Some(user), Some(env)) = (args.get(2).map(String::as_str), args.get(3), args.get(4)) {
        let cfg = bobby_discord::config::Config::load_from(env).expect(".env");
        let http = serenity::http::Http::new(&cfg.token);
        bobby_discord::meeting_glue::send_report(&http, serenity::all::UserId::new(user.parse().expect("user id")), &dir, &md).await;
        println!("[summary] sent by DM to {user}");
    }
}
