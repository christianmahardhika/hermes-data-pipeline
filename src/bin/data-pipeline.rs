/// Data Pipeline CLI Binary - Full Processor Implementation
/// SQLite → Transform → ArangoDB
use anyhow::{anyhow, Result};
use chrono::{DateTime, Duration, Utc};
use clap::{Parser, Subcommand};
use reqwest::Client;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use tracing::{error, info};

#[path = "../pdf_extract.rs"]
mod pdf_extract;
#[path = "../pdf_inspect.rs"]
mod pdf_inspect;
#[path = "../pdf_ocr.rs"]
mod pdf_ocr;
#[path = "../filing_http.rs"]
mod filing_http;
#[path = "../smar.rs"]
mod smar;
#[path = "../fundamental_math.rs"]
mod fundamental_math;

#[derive(Parser)]
#[command(name = "data-pipeline")]
#[command(about = "Hermes Data Pipeline CLI — SQLite → ArangoDB processor", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    ProcessStaged {
        #[arg(long)]
        db_path: PathBuf,
    },
    Correlate {
        #[arg(long, default_value_t = true)]
        portfolio: bool,
    },
    Fundamental {
        #[command(subcommand)]
        command: FundamentalCommands,
    },
}

#[derive(Subcommand)]
enum FundamentalCommands {
    Inspect {
        input: PathBuf,
        #[arg(long)]
        json: bool,
    },
    Extract {
        input: PathBuf,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        sqlite: Option<PathBuf>,
    },
    Ocr {
        input: PathBuf,
        #[arg(long, default_value_t = 8)]
        max_pages: usize,
        #[arg(long)]
        json: bool,
    },
    Sync {
        ticker: Option<String>,
        #[arg(long)]
        period: Option<String>,
        #[arg(long)]
        input: Option<PathBuf>,
        /// JSON array of {ticker, period, input} records for a bounded batch.
        #[arg(long, conflicts_with_all = ["ticker", "period", "input"])]
        watchlist: Option<PathBuf>,
        #[arg(long)]
        changed_only: bool,
        #[arg(long)]
        resume: bool,
        #[arg(long, default_value = "fundamental-cache")]
        cache: PathBuf,
        #[arg(long)]
        dry_run: bool,
    },
    Check { ticker: String, #[arg(long)] input: PathBuf, #[arg(long)] brief: bool, #[arg(long)] json: bool, #[arg(long)] as_of: Option<String> },
    Explain { ticker: String, #[arg(long)] metric: String, #[arg(long)] input: PathBuf },
    Screen { #[arg(long)] universe: PathBuf, #[arg(long)] exclude_portfolio: bool, #[arg(long, default_value_t = 10)] top: usize },
}

#[derive(Debug, Deserialize)]
struct BatchItem {
    ticker: String,
    period: String,
    input: PathBuf,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct BatchCheckpoint {
    completed: std::collections::BTreeSet<String>,
    hashes: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
struct StagedRecord {
    id: String,
    source: String,
    data_type: String, // 'commodity', 'bi_rate', 'rss', 'bps'
    data: String,      // JSON
    timestamp: String,
    processed: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    let cli = Cli::parse();

    match cli.command {
        Commands::ProcessStaged { db_path } => {
            process_staged_data(&db_path).await?;
        }
        Commands::Correlate { portfolio } => {
            run_correlation(portfolio).await?;
        }
        Commands::Fundamental {
            command: FundamentalCommands::Inspect { input, json },
        } => {
            let report = pdf_inspect::inspect(&input)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "pages={} digital={} scanned={} mixed={} consolidated={:?} notes={:?}",
                    report.pages,
                    report.summary.digital_pages,
                    report.summary.scanned_pages,
                    report.summary.mixed_pages,
                    report.summary.consolidated_statement_pages,
                    report.summary.notes_pages
                );
            }
        }
        Commands::Fundamental {
            command:
                FundamentalCommands::Extract {
                    input,
                    json,
                    sqlite,
                },
        } => {
            let rows = pdf_extract::extract(&input)?;
            if let Some(db) = sqlite {
                let conn = rusqlite::Connection::open(db)?;
                conn.execute_batch("CREATE TABLE IF NOT EXISTS extracted_facts (metric TEXT, scope TEXT, value REAL, normalized REAL, scale REAL, unit TEXT, period TEXT, evidence TEXT, PRIMARY KEY(metric,scope,period,evidence));")?;
                for r in &rows {
                    conn.execute(
                        "INSERT OR REPLACE INTO extracted_facts VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                        rusqlite::params![
                            r.metric,
                            r.scope,
                            r.value,
                            r.normalized,
                            r.scale,
                            r.unit,
                            r.period,
                            r.evidence
                        ],
                    )?;
                }
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                for row in rows {
                    println!(
                        "{}\t{}\t{}\t{}\t{}\t{}",
                        row.label, row.value, row.period, row.unit, row.page, row.location
                    );
                }
            }
        }
        Commands::Fundamental {
            command:
                FundamentalCommands::Ocr {
                    input,
                    max_pages,
                    json,
                },
        } => {
            let report = pdf_ocr::ocr(&input, max_pages)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "status={} pages={} reason={}",
                    report.status,
                    report.pages.len(),
                    report.reason.unwrap_or_default()
                );
            }
        }
        Commands::Fundamental {
            command:
                FundamentalCommands::Sync {
                    ticker,
                    period,
                    input,
                    watchlist,
                    changed_only,
                    resume,
                    cache,
                    dry_run,
                },
        } => {
            let mut items = if let Some(path) = watchlist {
                serde_json::from_slice::<Vec<BatchItem>>(&std::fs::read(path)?)?
            } else {
                vec![BatchItem { ticker: ticker.ok_or_else(|| anyhow!("ticker required"))?, period: period.ok_or_else(|| anyhow!("--period required"))?, input: input.ok_or_else(|| anyhow!("--input required"))? }]
            };
            if items.is_empty() { return Err(anyhow!("watchlist is empty")); }
            let checkpoint_path = cache.join("batch-checkpoint.json");
            let mut checkpoint = if resume && checkpoint_path.exists() { serde_json::from_slice(&std::fs::read(&checkpoint_path)?)? } else { BatchCheckpoint::default() };
            for item in items.drain(..) {
                let key = format!("{}:{}", item.ticker, item.period);
                if resume && checkpoint.completed.contains(&key) { continue; }
                let bytes = std::fs::read(&item.input)?;
                let hash = Sha256::digest(&bytes).iter().map(|b| format!("{:02x}", b)).collect::<String>();
                if changed_only && checkpoint.hashes.get(&key) == Some(&hash) { checkpoint.completed.insert(key); continue; }
                smar::sync(&item.ticker, &item.period, &item.input, &cache, dry_run)?;
                checkpoint.hashes.insert(key.clone(), hash);
                checkpoint.completed.insert(key);
                if resume && !dry_run { std::fs::create_dir_all(&cache)?; std::fs::write(&checkpoint_path, serde_json::to_vec_pretty(&checkpoint)?)?; }
            }
        }
        Commands::Fundamental { command: FundamentalCommands::Check { ticker, input, brief, json, as_of } } => {
            let report = run_fundamental_check(&ticker, &input, as_of.as_deref())?;
            if json {
                println!("{}", serde_json::to_string(&report)?);
            } else if brief {
                let b = format_check_brief(&report);
                println!("{b}");
            } else {
                println!("{}", serde_json::to_string_pretty(&report)?);
            }
        }
        Commands::Fundamental { command: FundamentalCommands::Explain { ticker, metric, input } } => {
            let out = run_fundamental_explain(&ticker, &metric, &input)?;
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
        Commands::Fundamental { command: FundamentalCommands::Screen { universe, exclude_portfolio, top } } => {
            let out = run_fundamental_screen(&universe, exclude_portfolio, top)?;
            println!("{}", serde_json::to_string_pretty(&out)?);
        }
    }

    Ok(())
}

async fn process_staged_data(db_path: &PathBuf) -> Result<()> {
    info!("🚀 Phase 2: Full Data Pipeline Processor");
    info!("📊 Database: {}", db_path.display());

    // Verify DB exists
    if !db_path.exists() {
        return Err(anyhow!("Database not found"));
    }

    let conn = Connection::open(db_path)?;
    info!("✅ Connected to SQLite");

    // Initialize schema if tables don't exist
    initialize_schema(&conn)?;

    // STEP 0: Adapt legacy collector tables into canonical staging.
    // This is idempotent and does not relabel RSS or mutate legacy payloads.
    let migrated = migrate_legacy_tables(&conn)?;
    info!("🔄 Canonical staging adapter: {} legacy records discovered", migrated);

    // STEP 1: Load canonical staged records
    info!("\n1️⃣  STEP 1: Load Staged Tables");
    let staged_records = load_staged_records(&conn)?;
    info!(
        "   📦 Loaded {} records (commodity={}, bi_rate={}, rss={}, bps={})",
        staged_records.len(),
        staged_records
            .iter()
            .filter(|r| r.data_type == "commodity")
            .count(),
        staged_records
            .iter()
            .filter(|r| r.data_type == "bi_rate")
            .count(),
        staged_records
            .iter()
            .filter(|r| r.data_type == "rss")
            .count(),
        staged_records
            .iter()
            .filter(|r| r.data_type == "bps")
            .count()
    );

    // STEP 2: Validate/deduplicate only. Sospol-Lab owns RSS collection and Prof Jiang labeling.
    info!("\n2️⃣  STEP 2: Validate & Deduplicate (no second sentiment labeling)");
    let cleansed = cleanse_and_synthesize(&staged_records)?;
    info!("   ✨ Accepted {} records", cleansed.len());
    info!("   - RSS sentiment synthesis: delegated to Sospol-Lab");

    // STEP 3: Correlation calculations. Never emit hardcoded correlations.
    info!("\n3️⃣  STEP 3: Calculate Correlations");
    let correlations = calculate_correlations(&cleansed)?;
    if correlations.is_empty() {
        info!("   ⚪ UNAVAILABLE — no valid staged observations");
    } else {
        for result in &correlations { info!("   📈 {}", result); }
    }

    // STEP 4: Push to ArangoDB (stub — would use HTTP client)
    info!("\n4️⃣  STEP 4: Upsert to ArangoDB");
    push_to_arangodb(&cleansed).await?;
    info!("   ✅ Inserted to:");
    info!("      - commodities: {} docs", staged_records.iter().filter(|r| r.data_type == "commodity").count());
    info!("      - bi_rate: {} docs", staged_records.iter().filter(|r| r.data_type == "bi_rate").count());
    info!("      - economic_indicators: {} docs", staged_records.iter().filter(|r| r.data_type == "bps").count());
    info!("      - articles: {} docs", staged_records.iter().filter(|r| r.data_type == "rss").count());

    // STEP 5: Mark as processed + purge old records
    info!("\n5️⃣  STEP 5: Mark Processed & Purge TTL");
    mark_processed(&conn, &staged_records)?;
    purge_old_records(&conn)?;
    info!("   ✅ Marked {} records as processed", staged_records.len());
    info!("   🗑️  Purged records > 7 days old");

    info!("\n✅ Pipeline complete — Ready for next cycle @ 15:00 WIB");
    Ok(())
}

/// Initialize SQLite schema if not exists
fn initialize_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS staged_data (
            id TEXT PRIMARY KEY,
            source TEXT NOT NULL,
            data_type TEXT NOT NULL,
            data TEXT NOT NULL,
            timestamp TEXT NOT NULL,
            processed INTEGER DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_processed ON staged_data(processed);
        CREATE INDEX IF NOT EXISTS idx_data_type ON staged_data(data_type);",
    )?;
    Ok(())
}

/// Copy legacy collector rows into canonical staged_data idempotently.
/// Sospol-Lab remains the owner of RSS sentiment; this only preserves existing fields.
fn migrate_legacy_tables(conn: &Connection) -> Result<usize> {
    let mut inserted = 0usize;
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch("CREATE UNIQUE INDEX IF NOT EXISTS idx_staged_source_type_payload ON staged_data(source, data_type, data);")?;

    let mut add = |id: String, source: &str, kind: &str, data: String, timestamp: String| -> Result<()> {
        let changed = tx.execute(
            "INSERT OR IGNORE INTO staged_data (id, source, data_type, data, timestamp, processed) VALUES (?, ?, ?, ?, ?, 0)",
            rusqlite::params![id, source, kind, data, timestamp],
        )?;
        inserted += changed;
        Ok(())
    };
    {
        let mut stmt = tx.prepare("SELECT id, symbol, price, timestamp, collected_at FROM commodities WHERE processed = 0")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, f64>(2)?, r.get::<_, Option<String>>(3)?, r.get::<_, String>(4)?)))?;
        for row in rows { let (id,symbol,price,ts,collected)=row?; add(format!("legacy-commodity-{}",id), "legacy:commodities", "commodity", json!({"symbol":symbol,"price":price,"timestamp":ts}).to_string(), ts.unwrap_or(collected))?; }
    }
    {
        let mut stmt = tx.prepare("SELECT id, rate, timestamp, collected_at FROM bi_rate WHERE processed = 0")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, String>(3)?)))?;
        for row in rows { let (id,rate,ts,collected)=row?; add(format!("legacy-bi-rate-{}",id), "legacy:bi_rate", "bi_rate", json!({"rate":rate,"timestamp":ts}).to_string(), ts.unwrap_or(collected))?; }
    }
    {
        let mut stmt = tx.prepare("SELECT id, title, symbols_mentioned, sentiment, source, timestamp, collected_at FROM rss_feeds WHERE processed = 0")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, Option<f64>>(3)?, r.get::<_, Option<String>>(4)?, r.get::<_, Option<String>>(5)?, r.get::<_, String>(6)?)))?;
        for row in rows { let (id,title,symbols,sentiment,source,ts,collected)=row?; add(format!("legacy-rss-{}",id), source.as_deref().unwrap_or("legacy:rss_feeds"), "rss", json!({"title":title,"symbols_mentioned":symbols,"sentiment":sentiment,"source":source}).to_string(), ts.unwrap_or(collected))?; }
    }
    tx.commit()?;
    Ok(inserted)
}

/// STEP 1: Query staged records
fn load_staged_records(conn: &Connection) -> Result<Vec<StagedRecord>> {
    let mut stmt = conn.prepare(
        "SELECT id, source, data_type, data, timestamp, processed FROM staged_data WHERE processed = 0"
    )?;

    let records = stmt
        .query_map([], |row| {
            Ok(StagedRecord {
                id: row.get(0)?,
                source: row.get(1)?,
                data_type: row.get(2)?,
                data: row.get(3)?,
                timestamp: row.get(4)?,
                processed: row.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(records)
}

/// STEP 2: Cleanse + deduplicate + Prof Jiang synthesis
fn cleanse_and_synthesize(records: &[StagedRecord]) -> Result<Vec<StagedRecord>> {
    let mut seen = std::collections::HashSet::new();
    let mut cleansed = Vec::new();

    for record in records {
        if record.data.parse::<serde_json::Value>().is_err() {
            tracing::warn!("Skipping {}: invalid JSON payload", record.id);
            continue;
        }
        // Deduplicate by source + type + exact payload. Preserve original payload.
        let key = format!("{}:{}:{}", record.source, record.data_type, record.data);
        if seen.insert(key) {
            // RSS collection and Prof Jiang labeling are owned by Sospol-Lab.
            // This processor only validates/deduplicates and preserves the payload.
            cleansed.push(record.clone());
        }
    }

    Ok(cleansed)
}

/// STEP 3: Calculate correlations (stub — would use correlation_engine::CorrelationEngine)
fn calculate_correlations(records: &[StagedRecord]) -> Result<Vec<String>> {
    let mut results = Vec::new();

    // Group by data_type
    for dt in &["commodity", "bi_rate", "bps", "rss"] {
        let count = records.iter().filter(|r| &r.data_type == dt).count();
        if count > 0 {
            results.push(format!("{}: {} records analyzed", dt, count));
        }
    }

    Ok(results)
}

/// STEP 4: Push to ArangoDB via HTTP
async fn push_to_arangodb(staged_records: &[StagedRecord]) -> Result<()> {
    let client = Client::builder().build()?;

    let arangodb_url = std::env::var("ARANGODB_URL")
        .or_else(|_| std::env::var("ARANGO_URL"))
        .or_else(|_| {
            let host = std::env::var("ARANGO_HOST")?;
            let port = std::env::var("ARANGO_PORT").unwrap_or_else(|_| "8529".to_string());
            Ok::<String, std::env::VarError>(format!("http://{}:{}", host, port))
        })
        .unwrap_or_else(|_| "http://localhost:8529".to_string());
    let arangodb_db = std::env::var("ARANGODB_DB")
        .or_else(|_| std::env::var("ARANGO_DATABASE"))
        .unwrap_or_else(|_| "hermes_finance".to_string());
    let arangodb_user = std::env::var("ARANGODB_USER")
        .or_else(|_| std::env::var("ARANGO_USER"))
        .unwrap_or_else(|_| "root".to_string());
    let arangodb_pass = std::env::var("ARANGODB_PASS")
        .or_else(|_| std::env::var("ARANGO_PASSWORD"))
        .unwrap_or_else(|_| "".to_string());

    // Group records by collection type
    for record in staged_records {
        let collection = match record.data_type.as_str() {
            // Canonical collections in the live `intelligence` database.
            // Keep the source data_type in the document; only the storage target is mapped here.
            "commodity" => "commodities",
            "bi_rate" => "bi_rate",
            "bps" => "economic_indicators",
            "rss" => "articles",
            _ => continue,
        };

        // Deterministic idempotency key: source/type/payload hash is represented by record.id.
        // ArangoDB receives overwrite/upsert semantics, not duplicate POST inserts.
        let doc = json!({
            "_key": record.id,
            "source": record.source,
            "data_type": record.data_type,
            "data": record.data,
            "timestamp": record.timestamp,
            "processed_at": Utc::now().to_rfc3339(),
        });

        let url = format!(
            "{db_url}/_db/{db_name}/_api/document/{collection}?overwriteMode=replace",
            db_url = arangodb_url,
            db_name = arangodb_db,
            collection = collection
        );

        match client
            .post(&url)
            .basic_auth(&arangodb_user, Some(&arangodb_pass))
            .json(&doc)
            .send()
            .await
        {
            Ok(resp) => {
                if resp.status().is_success() {
                    info!("   ✅ Upserted {} → {}", record.id, collection);
                } else {
                    let status = resp.status();
                    return Err(anyhow!("ArangoDB upsert failed for {}: {}", record.id, status));
                }
            }
            Err(e) => {
                return Err(anyhow!("ArangoDB connection failed: {}", e));
            }
        }
    }

    Ok(())
}

/// STEP 5: Mark as processed
fn mark_processed(conn: &Connection, records: &[StagedRecord]) -> Result<()> {
    for record in records {
        conn.execute(
            "UPDATE staged_data SET processed = 1 WHERE id = ?",
            [&record.id],
        )?;
    }
    Ok(())
}

/// STEP 5: Purge 7-day old records
fn purge_old_records(conn: &Connection) -> Result<()> {
    let cutoff = Utc::now() - Duration::days(7);
    let cutoff_str = cutoff.to_rfc3339();

    conn.execute("DELETE FROM staged_data WHERE timestamp < ?", [&cutoff_str])?;

    Ok(())
}

async fn run_correlation(_portfolio: bool) -> Result<()> {
    info!("🔗 Correlation Engine");
    info!("⚪ UNAVAILABLE — correlation computation is not implemented in this processor; no hardcoded estimates emitted");
    Ok(())
}

const PORTFOLIO_HOLDINGS: [&str; 11] = [
    "KLBF", "TLKM", "BBRI", "PTBA", "BJTM", "ADMF", "TAPG", "JPFA", "TSPC", "BMRI", "ASII",
];

fn is_holding_ticker(ticker: &str) -> bool {
    PORTFOLIO_HOLDINGS.iter().any(|h| h.eq_ignore_ascii_case(ticker))
}

fn infer_sector(ticker: &str, has_syirkah: bool) -> &'static str {
    if has_syirkah || matches!(ticker.to_ascii_uppercase().as_str(), "BMRI" | "BBRI" | "BBCA" | "BBNI" | "BJTM" | "BRIS") {
        "bank"
    } else {
        "industrial"
    }
}

fn load_facts_any(input: &PathBuf, ticker: &str) -> Result<Vec<smar::StoredFact>> {
    if let Some(db_path) = smar::resolve_sqlite_path(input) {
        return smar::load_facts_sqlite(&db_path, Some(ticker));
    }
    let val: Value = serde_json::from_slice(&std::fs::read(input)?)?;
    let mut out = Vec::new();
    let t = val["ticker"].as_str().unwrap_or(ticker).to_string();
    let iss = val["issuer"].as_str().unwrap_or("").to_string();
    let per = val["period"].as_str().unwrap_or("FY2025").to_string();
    if let Some(metrics) = val["metrics"].as_object() {
        for (k, v) in metrics {
            if let Some(num) = v["value"].as_f64() {
                let scale = v["scale"].as_f64().unwrap_or(1.0);
                out.push(smar::StoredFact {
                    ticker: t.clone(),
                    issuer: iss.clone(),
                    period: per.clone(),
                    metric: k.clone(),
                    value: num,
                    unit: v["unit"].as_str().unwrap_or("IDR").to_string(),
                    scale,
                    normalized: num * scale,
                    evidence: v["evidence"].as_str().unwrap_or("").to_string(),
                });
            }
        }
    }
    Ok(out)
}

fn run_fundamental_check(ticker: &str, input: &PathBuf, as_of: Option<&str>) -> Result<Value> {
    let facts = load_facts_any(input, ticker)?;
    if facts.is_empty() {
        return Ok(json!({
            "ticker": ticker.to_ascii_uppercase(),
            "as_of": as_of,
            "evidence_status": "partial",
            "classification": "bukti_kurang",
            "is_holding": is_holding_ticker(ticker),
            "quality_flags": ["missing_data"],
            "conclusion": "Data fundamental tidak ditemukan di sumber lokal; tidak diranking.",
            "source": input
        }));
    }
    let period = facts[0].period.clone();
    let issuer = facts[0].issuer.clone();
    let by_metric = |m: &str| facts.iter().find(|f| f.metric == m && f.period == period);

    let ni = by_metric("net_income_parent").map(|f| f.normalized);
    let eq = by_metric("total_equity").map(|f| f.normalized);
    let assets = by_metric("total_assets").map(|f| f.normalized);
    let liab = by_metric("total_liabilities").map(|f| f.normalized);
    let rev = by_metric("revenue").map(|f| f.normalized);
    let cfo = by_metric("cfo").map(|f| f.normalized);
    let eps = by_metric("eps_basic").map(|f| f.normalized);
    let capex = by_metric("capex").map(|f| f.normalized);
    let div_paid = by_metric("dividends_paid").map(|f| f.normalized);
    let gross = by_metric("gross_profit").map(|f| f.normalized);
    let op_prof = by_metric("operating_profit").map(|f| f.normalized);
    let has_syirkah = by_metric("temporary_syirkah_funds").is_some();
    let sector = infer_sector(ticker, has_syirkah);
    let is_bank = fundamental_math::is_financial_sector(sector);

    let core_ok = [assets, liab, eq, rev, ni, eps, cfo].iter().all(|x| x.is_some());
    let roe = ni.zip(eq).and_then(|(n, e)| (e > 0.0).then_some(n / e));
    let liab_to_eq = if is_bank { None } else { liab.zip(eq).and_then(|(l, e)| (e > 0.0).then_some(l / e)) };
    let cfo_to_ni = cfo.zip(ni).and_then(|(c, n)| (n > 0.0).then_some(c / n));
    let fcf = if is_bank { None } else { cfo.zip(capex).map(|(c, k)| c + k) }; // capex is negative outflow in CFO/CFI
    let net_margin = ni.zip(rev).and_then(|(n, r)| (r > 0.0).then_some(n / r));
    let op_margin = op_prof.zip(rev).and_then(|(o, r)| (r > 0.0).then_some(o / r));
    let gross_margin = gross.zip(rev).and_then(|(g, r)| (r > 0.0).then_some(g / r));

    let mut quality_flags = vec!["local_filing_only", "missing_price_and_shares", "missing_dps_schedule"];
    if is_bank {
        quality_flags.push("der_waived_financial_sector");
    }

    let ev = |m: &str| by_metric(m).map(|f| f.evidence.as_str()).unwrap_or("missing");
    let holding = is_holding_ticker(ticker);
    let classification = if !core_ok {
        "bukti_kurang"
    } else if holding {
        "holding_monitor"
    } else {
        "kandidat_riset"
    };

    Ok(json!({
        "ticker": ticker.to_ascii_uppercase(),
        "issuer": issuer,
        "period": period,
        "price": null,
        "as_of": as_of,
        "sector": sector,
        "is_holding": holding,
        "evidence_status": if core_ok { "complete_filing" } else { "partial" },
        "classification": classification,
        "thesis_change": if holding { Value::String("tidak_berubah_menunggu_harga_dan_dividen".into()) } else { Value::Null },
        "quality_flags": quality_flags,
        "answers": {
            "1_bisnis_bagus": {
                "assessment": if roe.is_some_and(|v| v > 0.10) { "solid" } else { "perlu_cek" },
                "roe_pct": roe.map(|v| (v * 10000.0).round() / 100.0),
                "net_margin_pct": net_margin.map(|v| (v * 10000.0).round() / 100.0),
                "operating_margin_pct": op_margin.map(|v| (v * 10000.0).round() / 100.0),
                "gross_margin_pct": gross_margin.map(|v| (v * 10000.0).round() / 100.0),
                "evidence": [ev("net_income_parent"), ev("total_equity"), ev("revenue")]
            },
            "2_neraca_sehat": {
                "assessment": if is_bank { "bank_der_waived" } else if liab_to_eq.is_some_and(|v| v < 1.0) { "konservatif" } else { "leverage_perlu_cek" },
                "liab_to_equity": liab_to_eq.map(|v| (v * 100.0).round() / 100.0),
                "total_assets_idr": assets,
                "total_liabilities_idr": liab,
                "total_equity_idr": eq,
                "evidence": [ev("total_assets"), ev("total_liabilities"), ev("total_equity")]
            },
            "3_laba_menjadi_kas": {
                "assessment": if cfo_to_ni.is_some_and(|v| v >= 0.8) { "kas_kuat" } else { "perlu_cek" },
                "cfo_idr": cfo,
                "net_income_parent_idr": ni,
                "cfo_to_ni": cfo_to_ni.map(|v| (v * 100.0).round() / 100.0),
                "fcf_idr": fcf,
                "evidence": [ev("cfo"), ev("net_income_parent")]
            },
            "4_dividen_berkelanjutan": {
                "assessment": "missing_dps_schedule",
                "dividends_paid_idr": div_paid,
                "dy_fy_pct": null,
                "dy_ttm_pct": null,
                "payout_pct": null,
                "evidence": [ev("dividends_paid")]
            },
            "5_harga_masuk_akal": {
                "assessment": "missing_price_and_shares",
                "eps_basic_idr": eps,
                "per": null,
                "pbv": null,
                "evidence": [ev("eps_basic")]
            }
        },
        "one_thing_to_verify": "Ambil harga pasar bertanggal dan riwayat dividen ex-date untuk menghitung PER, PBV, DY, dan payout tanpa estimasi.",
        "source": input
    }))
}

fn format_check_brief(r: &Value) -> String {
    let t = r["ticker"].as_str().unwrap_or("?");
    let p = r["period"].as_str().unwrap_or("?");
    let st = r["evidence_status"].as_str().unwrap_or("partial");
    let cls = r["classification"].as_str().unwrap_or("?");
    let roe = r["answers"]["1_bisnis_bagus"]["roe_pct"].as_f64().map(|v| format!("{v:.1}%")).unwrap_or_else(|| "N/A".into());
    let cfo_ni = r["answers"]["3_laba_menjadi_kas"]["cfo_to_ni"].as_f64().map(|v| format!("{v:.2}x")).unwrap_or_else(|| "N/A".into());
    let eps = r["answers"]["5_harga_masuk_akal"]["eps_basic_idr"].as_f64().map(|v| format!("Rp{v:.2}")).unwrap_or_else(|| "N/A".into());
    let mut s = format!("{t} ({p}) [{st} | {cls}] — ROE {roe}, CFO/NI {cfo_ni}, EPS {eps}. Harga/DY: missing (perlu harga & jadwal dividen).");
    s.truncate(1490);
    s
}

fn run_fundamental_explain(ticker: &str, metric: &str, input: &PathBuf) -> Result<Value> {
    let facts = load_facts_any(input, ticker)?;
    if let Some(f) = facts.iter().find(|f| f.metric.eq_ignore_ascii_case(metric)) {
        return Ok(json!({
            "ticker": f.ticker,
            "period": f.period,
            "metric": f.metric,
            "value": f.value,
            "unit": f.unit,
            "scale": f.scale,
            "normalized_idr": f.normalized,
            "formula": "direct_filing_fact = value * scale",
            "evidence": f.evidence,
            "source": input
        }));
    }
    Ok(json!({
        "ticker": ticker.to_ascii_uppercase(),
        "metric": metric,
        "status": "not_found",
        "available_metrics": facts.iter().map(|f| f.metric.as_str()).collect::<Vec<_>>(),
        "source": input
    }))
}

fn run_fundamental_screen(universe: &PathBuf, exclude_portfolio: bool, top: usize) -> Result<Value> {
    if let Some(db_path) = smar::resolve_sqlite_path(universe) {
        let all = smar::load_facts_sqlite(&db_path, None)?;
        let mut by_ticker: std::collections::BTreeMap<String, Vec<smar::StoredFact>> = std::collections::BTreeMap::new();
        for f in all {
            by_ticker.entry(f.ticker.clone()).or_default().push(f);
        }
        let mut ranked = Vec::new();
        for (t, facts) in by_ticker {
            let holding = is_holding_ticker(&t);
            if exclude_portfolio && holding {
                continue;
            }
            let get = |m: &str| facts.iter().find(|f| f.metric == m).map(|f| f.normalized);
            let roe = get("net_income_parent").zip(get("total_equity")).and_then(|(n, e)| (e > 0.0).then_some(n / e));
            let cfo_ni = get("cfo").zip(get("net_income_parent")).and_then(|(c, n)| (n > 0.0).then_some(c / n));
            let has_syirkah = get("temporary_syirkah_funds").is_some();
            let sector = infer_sector(&t, has_syirkah);
            let is_bank = fundamental_math::is_financial_sector(sector);
            let liab_eq = if is_bank { None } else { get("total_liabilities").zip(get("total_equity")).and_then(|(l, e)| (e > 0.0).then_some(l / e)) };
            ranked.push(json!({
                "ticker": t,
                "period": facts[0].period,
                "sector": sector,
                "is_holding": holding,
                "status": "partial_no_price",
                "roe_pct": roe.map(|v| (v * 10000.0).round() / 100.0),
                "cfo_to_ni": cfo_ni.map(|v| (v * 100.0).round() / 100.0),
                "liab_to_equity": liab_eq.map(|v| (v * 100.0).round() / 100.0),
                "eps_basic_idr": get("eps_basic"),
                "metrics_count": facts.len()
            }));
        }
        ranked.sort_by(|a, b| {
            let ra = a["roe_pct"].as_f64().unwrap_or(-1.0);
            let rb = b["roe_pct"].as_f64().unwrap_or(-1.0);
            rb.partial_cmp(&ra).unwrap_or(std::cmp::Ordering::Equal)
        });
        let selected: Vec<Value> = ranked.into_iter().take(top).collect();
        return Ok(json!({
            "coverage": selected.len(),
            "exclude_portfolio": exclude_portfolio,
            "candidates": selected,
            "quality_flags": ["local_filing_only", "missing_price_and_dps_for_full_christian_score"]
        }));
    }

    let rows: Vec<Value> = serde_json::from_slice(&std::fs::read(universe)?)?;
    let mut ranked = Vec::new();
    let mut partial = Vec::new();
    for r in rows {
        let t = r["ticker"].as_str().unwrap_or("");
        if exclude_portfolio && is_holding_ticker(t) {
            continue;
        }
        let sector = r["sector"].as_str().unwrap_or("industrial");
        let price = r["price"].as_f64().unwrap_or(0.0);
        let ratios = fundamental_math::ratios(
            price,
            r["eps"].as_f64(),
            r["bvps"].as_f64(),
            r["dps"].as_f64(),
            r["net_income"].as_f64(),
            r["equity_avg"].as_f64(),
            r["debt"].as_f64(),
            sector,
        );
        let sc = fundamental_math::christian_screen(ratios, sector);
        let entry = json!({
            "ticker": t,
            "sector": sector,
            "is_holding": is_holding_ticker(t),
            "score": sc.score,
            "max_score": sc.max_score,
            "status": sc.status,
            "dividend_gate": sc.dividend_gate,
            "der_waived": sc.der_waived,
            "flags": sc.flags,
            "reasons": sc.reasons
        });
        if sc.status == "partial" {
            partial.push(entry);
        } else {
            ranked.push(entry);
        }
    }
    ranked.sort_by(|a, b| b["score"].as_u64().cmp(&a["score"].as_u64()));
    let selected: Vec<Value> = ranked.into_iter().take(top).collect();
    Ok(json!({
        "coverage": selected.len(),
        "candidates": selected,
        "partial_unranked": partial,
        "quality_flags": ["local_only"]
    }))
}
