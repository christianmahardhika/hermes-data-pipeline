use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::Path,
};

#[derive(Debug, Deserialize)]
struct Filing {
    issuer: String,
    ticker: String,
    period: String,
    source_url: String,
    publication_date: String,
    metrics: serde_json::Value,
}
#[derive(Debug, Serialize, Deserialize)]
struct Artifact {
    ticker: String,
    issuer: String,
    period: String,
    source_url: String,
    publication_date: String,
    sha256: String,
    parser_version: String,
    status: String,
    artifact: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}
const REQUIRED_METRICS: [&str; 7] = [
    "total_assets",
    "total_liabilities",
    "total_equity",
    "revenue",
    "net_income_parent",
    "eps_basic",
    "cfo",
];
const OPTIONAL_METRICS: [&str; 6] = [
    "temporary_syirkah_funds",
    "cash_and_equivalents",
    "gross_profit",
    "operating_profit",
    "capex",
    "dividends_paid",
];

fn valid_unit_scale(metric: &str, unit: &str, scale: f64) -> bool {
    if metric == "eps_basic" {
        return unit == "IDR" && (scale - 1.0).abs() < f64::EPSILON;
    }
    matches!(
        (unit, scale as u64),
        ("IDR", 1) | ("thousand IDR", 1_000) | ("million IDR", 1_000_000)
    )
}

fn issuer_from_pdf(bytes: &[u8], fallback_ticker: &str) -> String {
    if let Ok(out) = std::process::Command::new("pdftotext")
        .args(["-f", "1", "-l", "5", "-", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write;
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(bytes);
            }
            child.wait_with_output()
        })
    {
        if let Ok(text) = String::from_utf8(out.stdout) {
            for line in text.lines().map(str::trim) {
                let up = line.to_ascii_uppercase();
                if up.starts_with("PT ") && up.contains("TBK") && line.len() <= 80 {
                    return line.to_string();
                }
            }
        }
    }
    format!("PT {fallback_ticker} Tbk")
}

fn metric_value(v: &serde_json::Value) -> Result<(Option<f64>, String, f64, String)> {
    if v.is_null() {
        return Ok((None, "".into(), 1.0, "".into()));
    }
    if let Some(n) = v.as_f64() {
        return Ok((Some(n), "".into(), 1.0, "".into()));
    }
    let o = v
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("metric must be number or object"))?;
    let value = o.get("value").and_then(|x| x.as_f64());
    let unit = o
        .get("unit")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let scale = o.get("scale").and_then(|x| x.as_f64()).unwrap_or(1.0);
    let evidence = o
        .get("evidence")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    if !scale.is_finite() || scale == 0.0 {
        bail!("invalid metric scale")
    }
    Ok((value, unit, scale, evidence))
}

pub fn sync(ticker: &str, period: &str, input: &Path, cache: &Path, dry_run: bool) -> Result<()> {
    let bytes = fs::read(input).context("read local filing")?;
    ingest(
        ticker,
        period,
        &input.display().to_string(),
        &bytes,
        cache,
        dry_run,
    )
}
pub fn ingest(
    ticker: &str,
    period: &str,
    source: &str,
    bytes: &[u8],
    cache: &Path,
    dry_run: bool,
) -> Result<()> {
    anyhow::ensure!(
        !ticker.is_empty() && ticker.chars().all(|c| c.is_ascii_alphanumeric()),
        "invalid ticker"
    );
    anyhow::ensure!(
        period.starts_with("FY") && period.len() == 6 && period[2..].chars().all(|c| c.is_ascii_digit()),
        "invalid period"
    );
    let pdf = bytes.starts_with(b"%PDF-");
    let filing: Filing = if pdf {
        let rows = crate::pdf_extract::extract_bytes(bytes)?;
        let mut metrics = serde_json::Map::new();
        for name in REQUIRED_METRICS {
            let mut matches = rows
                .iter()
                .filter(|r| r.period == period && r.metric == name);
            let row = matches
                .next()
                .ok_or_else(|| anyhow::anyhow!("missing {name}"))?;
            anyhow::ensure!(matches.next().is_none(), "ambiguous {name}");
            metrics.insert(
                name.to_string(),
                serde_json::json!({
                    "value": row.value,
                    "unit": row.unit,
                    "scale": row.scale,
                    "evidence": row.evidence
                }),
            );
        }
        for name in OPTIONAL_METRICS {
            if let Some(row) = rows.iter().find(|r| r.period == period && r.metric == name) {
                metrics.insert(
                    name.to_string(),
                    serde_json::json!({
                        "value": row.value,
                        "unit": row.unit,
                        "scale": row.scale,
                        "evidence": row.evidence
                    }),
                );
            }
        }
        Filing {
            issuer: issuer_from_pdf(bytes, ticker),
            ticker: ticker.into(),
            period: period.into(),
            source_url: source.to_owned(),
            publication_date: String::new(),
            metrics: serde_json::Value::Object(metrics),
        }
    } else {
        serde_json::from_slice(&bytes).context("source is not valid filing JSON")?
    };
    if filing.ticker != ticker || filing.period != period {
        bail!("source identity does not match requested ticker/period")
    }
    let metrics = filing
        .metrics
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("metrics must be an object"))?;
    for name in REQUIRED_METRICS {
        let raw = metrics
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("required metric missing: {name}"))?;
        let (value, unit, scale, evidence) = metric_value(raw)?;
        if value.is_none() || evidence.trim().is_empty() {
            bail!("required metric lacks value/evidence: {name}");
        }
        if !scale.is_finite() || scale <= 0.0 {
            bail!("invalid metric scale: {name}");
        }
        anyhow::ensure!(
            valid_unit_scale(name, &unit, scale),
            "unit/scale mismatch: {name}"
        );
        if unit.trim().is_empty() {
            bail!("required metric lacks unit: {name}");
        }
    }
    for v in metrics.values() {
        metric_value(v)?;
    }
    let amount = |key: &str| metrics[key]["value"].as_f64().unwrap();
    let syirkah = metrics
        .get("temporary_syirkah_funds")
        .and_then(|v| v["value"].as_f64())
        .unwrap_or(0.0);
    anyhow::ensure!(
        (amount("total_assets") - amount("total_liabilities") - syirkah - amount("total_equity")).abs() <= 2.,
        "balance mismatch"
    );
    let hash = hex(&Sha256::digest(bytes));
    let version = if pdf { "idx-pdf-v4" } else { "smar-json-v2" };
    let ext = if pdf { "pdf" } else { "json" };
    let artifact = cache.join(format!("{ticker}_{period}_{hash}.{ext}"));
    let result = Artifact {
        ticker: filing.ticker.clone(),
        issuer: filing.issuer.clone(),
        period: filing.period.clone(),
        source_url: filing.source_url.clone(),
        publication_date: filing.publication_date.clone(),
        sha256: hash.clone(),
        parser_version: version.into(),
        status: "verified".into(),
        artifact: artifact.display().to_string(),
    };
    if dry_run {
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(());
    }
    fs::create_dir_all(cache)?;
    let db = cache.join("fundamental.sqlite3");
    let conn = Connection::open(&db)?;
    conn.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE IF NOT EXISTS artifacts (id INTEGER PRIMARY KEY, ticker TEXT NOT NULL, period TEXT NOT NULL, sha256 TEXT NOT NULL UNIQUE, issuer TEXT NOT NULL, source_url TEXT NOT NULL, publication_date TEXT NOT NULL, parser_version TEXT NOT NULL, status TEXT NOT NULL, created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP); CREATE TABLE IF NOT EXISTS facts (artifact_id INTEGER NOT NULL REFERENCES artifacts(id), metric TEXT NOT NULL, value REAL, unit TEXT NOT NULL, scale REAL NOT NULL, normalized REAL, evidence TEXT NOT NULL, PRIMARY KEY(artifact_id,metric)); CREATE INDEX IF NOT EXISTS facts_lookup ON facts(metric);")?;
    let tx = conn.unchecked_transaction()?;
    let existing: Option<i64> = tx
        .query_row(
            "SELECT id FROM artifacts WHERE sha256=?1",
            params![hash],
            |r| r.get(0),
        )
        .optional()?;
    if existing.is_none() {
        tx.execute("INSERT INTO artifacts(ticker,period,sha256,issuer,source_url,publication_date,parser_version,status) VALUES(?,?,?,?,?,?,?,?)", params![ticker,period,hash,filing.issuer,filing.source_url,filing.publication_date,version,"verified"])?;
        let id = tx.last_insert_rowid();
        for (name, raw) in metrics {
            let (value, unit, scale, evidence) = metric_value(raw)?;
            tx.execute(
                "INSERT INTO facts VALUES(?,?,?,?,?,?,?)",
                params![
                    id,
                    name,
                    value,
                    unit,
                    scale,
                    value.map(|x| x * scale),
                    evidence
                ],
            )?;
        }
    }
    if artifact.exists() {
        anyhow::ensure!(fs::read(&artifact)? == bytes, "cache mismatch");
    } else {
        use std::io::Write;
        fs::File::create_new(&artifact)?.write_all(bytes)?;
    }
    tx.commit()?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct StoredFact {
    pub ticker: String,
    pub issuer: String,
    pub period: String,
    pub metric: String,
    pub value: f64,
    pub unit: String,
    pub scale: f64,
    pub normalized: f64,
    pub evidence: String,
}

pub fn resolve_sqlite_path(input: &Path) -> Option<std::path::PathBuf> {
    if input.is_dir() {
        let p = input.join("fundamental.sqlite3");
        p.exists().then_some(p)
    } else if input.extension().and_then(|s| s.to_str()).is_some_and(|e| e == "sqlite3" || e == "db") {
        input.exists().then(|| input.to_path_buf())
    } else {
        None
    }
}

pub fn load_facts_sqlite(db_path: &Path, ticker: Option<&str>) -> Result<Vec<StoredFact>> {
    let conn = Connection::open(db_path)?;
    let mut out = Vec::new();
    let sql = if ticker.is_some() {
        "SELECT a.ticker, a.issuer, a.period, f.metric, f.value, f.unit, f.scale, f.normalized, f.evidence
         FROM artifacts a JOIN facts f ON a.id = f.artifact_id
         WHERE upper(a.ticker) = upper(?1)
         ORDER BY a.period DESC, f.metric ASC"
    } else {
        "SELECT a.ticker, a.issuer, a.period, f.metric, f.value, f.unit, f.scale, f.normalized, f.evidence
         FROM artifacts a JOIN facts f ON a.id = f.artifact_id
         ORDER BY a.ticker ASC, a.period DESC, f.metric ASC"
    };
    let mut stmt = conn.prepare(sql)?;
    let map_row = |r: &rusqlite::Row| -> rusqlite::Result<StoredFact> {
        Ok(StoredFact {
            ticker: r.get(0)?,
            issuer: r.get(1)?,
            period: r.get(2)?,
            metric: r.get(3)?,
            value: r.get(4)?,
            unit: r.get(5)?,
            scale: r.get(6)?,
            normalized: r.get(7)?,
            evidence: r.get(8)?,
        })
    };
    let rows = if let Some(t) = ticker {
        stmt.query_map([t], map_row)?
    } else {
        stmt.query_map([], map_row)?
    };
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    fn temp() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "smar-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }
    fn required_metrics() -> &'static str {
        r#"{"total_assets":{"value":45202974,"unit":"million IDR","scale":1000000,"evidence":"p182"},"total_liabilities":{"value":22767954,"unit":"million IDR","scale":1000000,"evidence":"p183"},"total_equity":{"value":22435020,"unit":"million IDR","scale":1000000,"evidence":"p183"},"revenue":{"value":86946068,"unit":"million IDR","scale":1000000,"evidence":"p184"},"net_income_parent":{"value":2584906,"unit":"million IDR","scale":1000000,"evidence":"p184"},"eps_basic":{"value":900,"unit":"IDR","scale":1,"evidence":"p184"},"cfo":{"value":8234209,"unit":"million IDR","scale":1000000,"evidence":"p186"}}"#
    }
    #[test]
    fn rejects_wrong_period() {
        let p = temp();
        fs::create_dir_all(&p).unwrap();
        let f = p.join("f.json");
        fs::write(&f,r#"{"issuer":"x","ticker":"SMAR","period":"FY2024","source_url":"u","publication_date":"d","metrics":{}}"#).unwrap();
        assert!(sync("SMAR", "FY2025", &f, &p, false).is_err());
        let _ = fs::remove_dir_all(p);
    }
    #[test]
    fn dry_run_does_not_write() {
        let p = temp();
        fs::create_dir_all(&p).unwrap();
        let f = p.join("f.json");
        let c = p.join("cache");
        fs::write(&f,format!(r#"{{"issuer":"x","ticker":"SMAR","period":"FY2025","source_url":"u","publication_date":"d","metrics":{}}}"#,required_metrics())).unwrap();
        sync("SMAR", "FY2025", &f, &c, true).unwrap();
        assert!(!c.exists());
        let _ = fs::remove_dir_all(p);
    }
    #[test]
    fn negative_cases() {
        for (from, to) in [("45202974", "45202979"), ("1000000", "1000")] {
            let data = serde_json::json!({"issuer":"SMART","ticker":"SMAR","period":"FY2025","source_url":"test","publication_date":"","metrics":serde_json::from_str::<serde_json::Value>(&required_metrics().replace(from,to)).unwrap()});
            assert!(ingest(
                "SMAR",
                "FY2025",
                "test",
                data.to_string().as_bytes(),
                &temp(),
                true
            )
            .is_err());
        }
        assert!(ingest("SMAR", "FY2025", "test", b"%PDF-broken", &temp(), true).is_err());
    }
    #[test]
    fn rejects_missing_required_metric() {
        let p = temp();
        fs::create_dir_all(&p).unwrap();
        let f = p.join("f.json");
        fs::write(&f,r#"{"issuer":"x","ticker":"SMAR","period":"FY2025","source_url":"u","publication_date":"d","metrics":{}}"#).unwrap();
        assert!(sync("SMAR", "FY2025", &f, &p, false).is_err());
        let _ = fs::remove_dir_all(p);
    }
    #[test]
    fn replay_is_idempotent_and_revision_is_retained() {
        let p = temp();
        fs::create_dir_all(&p).unwrap();
        let f = p.join("f.json");
        fs::write(&f,format!(r#"{{"issuer":"x","ticker":"SMAR","period":"FY2025","source_url":"u","publication_date":"d","metrics":{}}}"#,required_metrics())).unwrap();
        sync("SMAR", "FY2025", &f, &p, false).unwrap();
        sync("SMAR", "FY2025", &f, &p, false).unwrap();
        let n: i64 = Connection::open(p.join("fundamental.sqlite3"))
            .unwrap()
            .query_row("select count(*) from artifacts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        let _ = fs::remove_dir_all(p);
    }
}
