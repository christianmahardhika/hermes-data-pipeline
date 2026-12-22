use anyhow::Result;
use chrono::Local;
use std::path::Path;
use tracing::info;

mod staging {
    use rusqlite::{params, Connection, Result};
    use std::path::Path;

    pub struct StagingDb;

    impl StagingDb {
        pub fn insert_commodity(db_path: &Path, symbol: &str, price: f64, timestamp: &str) -> Result<()> {
            let conn = Connection::open(db_path)?;
            conn.execute(
                "INSERT OR REPLACE INTO commodities (symbol, price, timestamp, collected_at) 
                 VALUES (?, ?, ?, datetime('now'))",
                params![symbol, price, timestamp],
            )?;
            Ok(())
        }
    }
}

fn main() -> Result<()> {
    tracing_subscriber::fmt::init();

    let db_path = "./staging/staging.db";
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();

    info!("🚀 Commodity Collector started");

    // Initialize DB if needed
    if !Path::new(db_path).exists() {
        std::fs::create_dir_all("./staging")?;
    }

    // Fetch commodity prices (mock for now, replace with yfinance)
    let commodities = vec![
        ("NICKEL", 15_800.0),
        ("COAL", 95.5),
        ("CPO", 3_450.0),
        ("GOLD", 2_050.0),
    ];

    for (symbol, price) in commodities {
        staging::StagingDb::insert_commodity(Path::new(db_path), symbol, price, &now)?;
        info!("📦 {}: ${}", symbol, price);
    }

    info!("✅ Commodity Collector complete @ {}", now);
    Ok(())
}
