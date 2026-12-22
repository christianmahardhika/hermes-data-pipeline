use anyhow::Result;
use chrono::Local;
use tracing::info;

fn main() -> Result<()> {
    tracing_subscriber::fmt::init();

    let db_path = "./staging/staging.db";
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();

    info!("🚀 News Collector started");

    // Mock news fetch (replace with RSS feeders)
    let news_items = vec![
        ("INCO rally on nickel surge", "INCO,NICKEL", 0.75),
        ("BI cuts rates to support growth", "BMRI,BBRI,BI_RATE", 0.65),
        ("IDR weakens on rate differentials", "IDR,FOREX", -0.45),
    ];

    let conn = rusqlite::Connection::open(db_path)?;

    for (title, symbols, sentiment) in news_items {
        conn.execute(
            "INSERT INTO rss_feeds (title, symbols_mentioned, sentiment, timestamp, collected_at) 
             VALUES (?, ?, ?, ?, datetime('now'))",
            rusqlite::params![title, symbols, sentiment, now],
        )?;
        info!("📰 {}", title);
    }

    info!("✅ News Collector complete @ {}", now);
    Ok(())
}
