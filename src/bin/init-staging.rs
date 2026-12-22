use anyhow::Result;
use rusqlite::Connection;
use std::path::Path;
use tracing::info;

fn main() -> Result<()> {
    tracing_subscriber::fmt::init();

    let db_path = "./staging/staging.db";
    std::fs::create_dir_all("./staging")?;

    info!("🔧 Initializing staging database...");

    let conn = Connection::open(db_path)?;

    // Create tables
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS commodities (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            symbol TEXT NOT NULL,
            price REAL NOT NULL,
            timestamp TEXT,
            collected_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            processed BOOLEAN DEFAULT 0
        );

        CREATE TABLE IF NOT EXISTS bi_rate (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            rate REAL NOT NULL,
            timestamp TEXT,
            collected_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            processed BOOLEAN DEFAULT 0
        );

        CREATE TABLE IF NOT EXISTS rss_feeds (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT NOT NULL,
            symbols_mentioned TEXT,
            sentiment REAL,
            source TEXT,
            timestamp TEXT,
            collected_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            processed BOOLEAN DEFAULT 0
        );

        CREATE TABLE IF NOT EXISTS bps_data (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            indicator_name TEXT NOT NULL,
            value REAL,
            timestamp TEXT,
            collected_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            processed BOOLEAN DEFAULT 0
        );

        CREATE INDEX IF NOT EXISTS idx_commodities_symbol ON commodities(symbol);
        CREATE INDEX IF NOT EXISTS idx_rss_processed ON rss_feeds(processed);
        CREATE INDEX IF NOT EXISTS idx_bi_processed ON bi_rate(processed);
        CREATE INDEX IF NOT EXISTS idx_bps_processed ON bps_data(processed);",
    )?;

    info!("✅ Staging database initialized @ {}", db_path);
    Ok(())
}
