use anyhow::{Result, anyhow};
use chrono::Utc;
use serde_json::json;
use std::time::Duration;
use tracing::{info, warn, error};

#[tokio::main]
async fn main() -> Result<()> {
    // Silent mode: errors go to stderr only
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_writer(std::io::stderr)
        .init();

    let arangodb_url = std::env::var("ARANGODB_URL")
        .unwrap_or_else(|_| "http://localhost:8529".to_string());

    // Fetch BI rate (live → fallback to reference)
    let bi_rate = match fetch_bi_rate().await {
        Ok(rate) => {
            info!("✅ BI rate fetched: {:.2}%", rate);
            (rate, "LIVE")
        }
        Err(e) => {
            warn!("⚠️  BI rate fetch failed, using reference: {}", e);
            eprintln!("BI_RATE_FETCH_ERROR: {}", e);
            (5.50, "CACHED")
        }
    };

    // Fetch inflation (BPS API with fallback)
    let inflation = match fetch_inflation().await {
        Ok(inf) => {
            info!("✅ Inflation fetched: {:.2}%", inf);
            (inf, "LIVE")
        }
        Err(e) => {
            warn!("⚠️  Inflation fetch failed, using reference: {}", e);
            eprintln!("INFLATION_FETCH_ERROR: {}", e);
            (2.87, "CACHED")
        }
    };

    // Fetch USD/IDR rate (FX)
    let usdidr = match fetch_usdidr().await {
        Ok(rate) => {
            info!("✅ USD/IDR fetched: {:.0}", rate);
            (rate, "LIVE")
        }
        Err(e) => {
            warn!("⚠️  USD/IDR fetch failed, using reference: {}", e);
            eprintln!("USDIDR_FETCH_ERROR: {}", e);
            (16250.0, "CACHED")
        }
    };

    // Portfolio correlations (simplified for now — could query real position data)
    // Typical pattern: rate cuts → bank stocks rally (negative correlation)
    let bmri_correlation = -0.15;
    let bbri_correlation = -0.12;

    // Build document
    let now = Utc::now();
    let data_quality = if bi_rate.1 == "LIVE" && inflation.1 == "LIVE" && usdidr.1 == "LIVE" {
        "LIVE"
    } else {
        "CACHED"
    };

    let document = json!({
        "timestamp": now,
        "bi_7drr": bi_rate.0,
        "inflation_yoy": inflation.0,
        "usdidr_rate": usdidr.0,
        "bmri_positions": 10,
        "bbri_positions": 8,
        "bmri_bi_rate_correlation": bmri_correlation,
        "bbri_bi_rate_correlation": bbri_correlation,
        "data_quality": data_quality,
        "anomalies": []
    });

    // Store to ArangoDB
    match store_to_arangodb(&arangodb_url, document).await {
        Ok(_) => {
            info!("✅ Data stored to ArangoDB");
            std::process::exit(0);
        }
        Err(e) => {
            error!("❌ ArangoDB storage failed: {}", e);
            eprintln!("ARANGODB_STORAGE_ERROR: {}", e);
            std::process::exit(1);
        }
    }
}

async fn fetch_bi_rate() -> Result<f64> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;

    // Try BI official website (HTML scrape)
    let resp = client
        .get("https://www.bi.go.id/id/statistik/indikator/bi-7day-rrp/")
        .send()
        .await?;

    let html = resp.text().await?;
    
    // Simple regex to find percentage in HTML
    if let Some(caps) = regex::Regex::new(r"([0-9]+[,.]?[0-9]*)\s*%")?
        .captures_iter(&html)
        .next()
    {
        let rate_str = caps.get(1).unwrap().as_str().replace(',', ".");
        let rate: f64 = rate_str.parse()?;
        if rate > 0.0 && rate < 20.0 {
            return Ok(rate);
        }
    }

    Err(anyhow!("Could not parse BI rate from HTML"))
}

async fn fetch_inflation() -> Result<f64> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;

    // BPS API (Indonesian statistics bureau)
    let bps_key = std::env::var("BPS_API_KEY").ok();
    if bps_key.is_none() {
        return Err(anyhow!("BPS_API_KEY not set"));
    }

    let url = format!(
        "https://webapi.bps.go.id/v1/api/list?var=7&key={}",
        bps_key.unwrap()
    );

    let resp = client.get(&url).send().await?;
    let data: serde_json::Value = resp.json().await?;

    // Parse response
    if let Some(data_array) = data.get("data").and_then(|d| d.as_array()) {
        if !data_array.is_empty() {
            if let Some(val_str) = data_array[0].get("val").and_then(|v| v.as_str()) {
                let inflation: f64 = val_str.parse()?;
                return Ok(inflation);
            }
        }
    }

    Err(anyhow!("No inflation data in BPS response"))
}

async fn fetch_usdidr() -> Result<f64> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;

    // Try BI currency rates endpoint
    let resp = client
        .get("https://www.bi.go.id/id/moneter/informasi-kurs/transaksi-bi/")
        .send()
        .await?;

    let html = resp.text().await?;

    // Find USD/IDR rate in HTML
    if let Some(caps) = regex::Regex::new(r"USD[^0-9]*([0-9]{4,5}[,.]?[0-9]{0,2})")?
        .captures_iter(&html)
        .next()
    {
        let rate_str = caps.get(1).unwrap().as_str().replace(',', ".");
        let rate: f64 = rate_str.parse()?;
        if rate > 10000.0 && rate < 20000.0 {
            return Ok(rate);
        }
    }

    Err(anyhow!("Could not parse USD/IDR from HTML"))
}

async fn store_to_arangodb(
    url: &str,
    document: serde_json::Value,
) -> Result<()> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()?;

    let response = client
        .post(&format!("{url}/_db/_system/_api/document/monetary_policy"))
        .json(&document)
        .send()
        .await?;

    if response.status().is_success() {
        Ok(())
    } else {
        let error_text = response.text().await?;
        Err(anyhow!("ArangoDB insert failed: {}", error_text))
    }
}
