//! ArangoDB collection schemas and initialization
//!
//! Defines document structures and collection setup for the Hermes
//! intelligence pipeline. Each struct maps directly to an ArangoDB
//! collection document with proper serialization for storage and retrieval.

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tracing::info;
use uuid::Uuid;

use crate::arangodb::{ArangoClient, ArangoOperations};

// ─── Collection Names ────────────────────────────────────────────────────────

/// Commodity price and volatility data (gold, oil, CPO, etc.)
pub const COLLECTION_COMMODITIES: &str = "commodities";
/// Central bank rates, policy signals, BI rate decisions
pub const COLLECTION_MONETARY_POLICY: &str = "monetary_policy";
/// Macro indicators: GDP, inflation, trade balance, unemployment
pub const COLLECTION_ECONOMIC_INDICATORS: &str = "economic_indicators";
/// Enriched market articles with sentiment and entity extraction
pub const COLLECTION_MARKET_ARTICLES: &str = "market_articles";

/// All managed collections in initialization order
pub const ALL_COLLECTIONS: &[&str] = &[
    COLLECTION_COMMODITIES,
    COLLECTION_MONETARY_POLICY,
    COLLECTION_ECONOMIC_INDICATORS,
    COLLECTION_MARKET_ARTICLES,
];

// ─── Document Schemas ────────────────────────────────────────────────────────

/// Commodity price document
///
/// Tracks real-time and historical commodity pricing with volatility metrics.
/// Covers assets like gold (XAU), crude oil (WTI/Brent), palm oil (CPO),
/// and other commodities relevant to Indonesian market analysis.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommodityDocument {
    /// ArangoDB document key (auto-generated if None on insert)
    #[serde(rename = "_key", skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,

    /// Unique document identifier
    pub id: Uuid,

    /// Commodity ticker symbol (e.g., "XAU", "WTI", "CPO", "NICKEL")
    pub ticker: String,

    /// Current price in USD (or local currency, see `currency` field)
    pub price: f64,

    /// Implied or historical volatility (annualized, 0.0–1.0+ scale)
    pub volatility: f64,

    /// Optional currency denomination (defaults to USD)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,

    /// Price change percentage from previous close
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change_pct: Option<f64>,

    /// Data source identifier (e.g., "yahoo_finance", "bloomberg")
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,

    /// Timestamp of the price observation
    pub timestamp: DateTime<Utc>,

    /// Document creation time
    pub created_at: DateTime<Utc>,
}

impl CommodityDocument {
    /// Create a new commodity price document
    pub fn new(ticker: String, price: f64, volatility: f64) -> Self {
        let now = Utc::now();
        Self {
            key: None,
            id: Uuid::new_v4(),
            ticker,
            price,
            volatility,
            currency: None,
            change_pct: None,
            source: None,
            timestamp: now,
            created_at: now,
        }
    }

    /// Set the observation timestamp (for historical data ingestion)
    pub fn with_timestamp(mut self, ts: DateTime<Utc>) -> Self {
        self.timestamp = ts;
        self
    }

    /// Set data source
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// Set currency denomination
    pub fn with_currency(mut self, currency: impl Into<String>) -> Self {
        self.currency = Some(currency.into());
        self
    }
}

// ─── Monetary Policy ─────────────────────────────────────────────────────────

/// Policy signal direction derived from rate decisions
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicySignal {
    /// Rate held steady
    Hold,
    /// Rate increased (hawkish)
    Hike,
    /// Rate decreased (dovish)
    Cut,
    /// Forward guidance suggests tightening
    HawkishGuidance,
    /// Forward guidance suggests easing
    DovishGuidance,
    /// Ambiguous or mixed signals
    Neutral,
}

/// Type of interest rate or policy tool
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RateType {
    /// Bank Indonesia 7-day reverse repo rate
    BiRate,
    /// US Federal Funds Rate
    FedFundsRate,
    /// Overnight interbank lending rate
    OvernightRate,
    /// Deposit facility rate
    DepositFacility,
    /// Lending facility rate
    LendingFacility,
    /// Reserve requirement ratio
    ReserveRequirement,
    /// Custom/other rate type
    Other(String),
}

/// Monetary policy document
///
/// Records central bank rate decisions, policy signals, and forward guidance.
/// Primarily tracks Bank Indonesia (BI) and Federal Reserve decisions that
/// impact Indonesian equity and currency markets.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonetaryPolicyDocument {
    /// ArangoDB document key
    #[serde(rename = "_key", skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,

    /// Unique document identifier
    pub id: Uuid,

    /// Type of rate being reported
    pub rate_type: RateType,

    /// Rate value as percentage (e.g., 6.25 for 6.25%)
    pub value: f64,

    /// Previous rate value for delta calculation
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_value: Option<f64>,

    /// Interpreted policy signal
    pub signal: PolicySignal,

    /// Issuing institution (e.g., "Bank Indonesia", "Federal Reserve")
    #[serde(skip_serializing_if = "Option::is_none")]
    pub institution: Option<String>,

    /// Brief summary or statement excerpt
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement_summary: Option<String>,

    /// Effective date of the policy decision
    pub timestamp: DateTime<Utc>,

    /// Document creation time
    pub created_at: DateTime<Utc>,
}

impl MonetaryPolicyDocument {
    /// Create a new monetary policy document
    pub fn new(rate_type: RateType, value: f64, signal: PolicySignal) -> Self {
        let now = Utc::now();
        Self {
            key: None,
            id: Uuid::new_v4(),
            rate_type,
            value,
            previous_value: None,
            signal,
            institution: None,
            statement_summary: None,
            timestamp: now,
            created_at: now,
        }
    }

    /// Set issuing institution
    pub fn with_institution(mut self, institution: impl Into<String>) -> Self {
        self.institution = Some(institution.into());
        self
    }

    /// Set previous rate value for delta tracking
    pub fn with_previous_value(mut self, prev: f64) -> Self {
        self.previous_value = Some(prev);
        self
    }

    /// Set the decision/effective timestamp
    pub fn with_timestamp(mut self, ts: DateTime<Utc>) -> Self {
        self.timestamp = ts;
        self
    }
}

// ─── Economic Indicators ─────────────────────────────────────────────────────

/// Economic indicator document
///
/// Stores macro-economic data points: GDP growth, inflation (CPI/PPI),
/// trade balance, unemployment, PMI, and other indicators used for
/// market regime classification.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EconomicIndicatorDocument {
    /// ArangoDB document key
    #[serde(rename = "_key", skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,

    /// Unique document identifier
    pub id: Uuid,

    /// Indicator variable name (e.g., "gdp_growth", "cpi_yoy", "pmi_manufacturing")
    pub variable: String,

    /// Indicator value (units depend on variable type)
    pub value: f64,

    /// Unit of measurement (e.g., "percent", "index", "billion_usd")
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,

    /// Country/region code (ISO 3166-1 alpha-2, e.g., "ID", "US")
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,

    /// Reporting period (e.g., "2026-Q2", "2026-07")
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period: Option<String>,

    /// Previous period value for trend analysis
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_value: Option<f64>,

    /// Data source (e.g., "bps.go.id", "fred", "world_bank")
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,

    /// Observation/release timestamp
    pub timestamp: DateTime<Utc>,

    /// Document creation time
    pub created_at: DateTime<Utc>,
}

impl EconomicIndicatorDocument {
    /// Create a new economic indicator document
    pub fn new(variable: String, value: f64) -> Self {
        let now = Utc::now();
        Self {
            key: None,
            id: Uuid::new_v4(),
            variable,
            value,
            unit: None,
            country: None,
            period: None,
            previous_value: None,
            source: None,
            timestamp: now,
            created_at: now,
        }
    }

    /// Set country code
    pub fn with_country(mut self, country: impl Into<String>) -> Self {
        self.country = Some(country.into());
        self
    }

    /// Set reporting period
    pub fn with_period(mut self, period: impl Into<String>) -> Self {
        self.period = Some(period.into());
        self
    }

    /// Set data source
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// Set observation timestamp
    pub fn with_timestamp(mut self, ts: DateTime<Utc>) -> Self {
        self.timestamp = ts;
        self
    }
}

// ─── Market Articles ─────────────────────────────────────────────────────────

/// Sentiment classification for market articles
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sentiment {
    /// Strong positive market signal
    VeryBullish,
    /// Positive outlook
    Bullish,
    /// No clear directional signal
    Neutral,
    /// Negative outlook
    Bearish,
    /// Strong negative market signal
    VeryBearish,
}

/// Market article document
///
/// Enriched news/analysis articles with NLP-extracted metadata including
/// sentiment scores, ticker mentions, and topic classification. Used for
/// market sentiment aggregation and signal generation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketArticleDocument {
    /// ArangoDB document key
    #[serde(rename = "_key", skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,

    /// Unique document identifier
    pub id: Uuid,

    /// Article headline/title
    pub title: String,

    /// Full article content or summary
    pub content: String,

    /// Stock/commodity tickers mentioned in the article
    pub ticker_mentions: Vec<String>,

    /// Overall sentiment classification
    pub sentiment: Sentiment,

    /// Numeric sentiment score (-1.0 to 1.0) for finer granularity
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sentiment_score: Option<f64>,

    /// Original article URL
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,

    /// Content source (e.g., "reuters", "cnbc_indonesia", "bisnis_com")
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,

    /// Article publication timestamp
    pub timestamp: DateTime<Utc>,

    /// Document creation time (when ingested into pipeline)
    pub created_at: DateTime<Utc>,
}

impl MarketArticleDocument {
    /// Create a new market article document
    pub fn new(
        title: String,
        content: String,
        ticker_mentions: Vec<String>,
        sentiment: Sentiment,
    ) -> Self {
        let now = Utc::now();
        Self {
            key: None,
            id: Uuid::new_v4(),
            title,
            content,
            ticker_mentions,
            sentiment,
            sentiment_score: None,
            url: None,
            source: None,
            timestamp: now,
            created_at: now,
        }
    }

    /// Set article URL
    pub fn with_url(mut self, url: impl Into<String>) -> Self {
        self.url = Some(url.into());
        self
    }

    /// Set content source
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// Set numeric sentiment score
    pub fn with_sentiment_score(mut self, score: f64) -> Self {
        self.sentiment_score = Some(score.clamp(-1.0, 1.0));
        self
    }

    /// Set publication timestamp
    pub fn with_timestamp(mut self, ts: DateTime<Utc>) -> Self {
        self.timestamp = ts;
        self
    }
}

// ─── Collection Initialization ───────────────────────────────────────────────

/// Initialize all schema-managed collections in ArangoDB.
///
/// Creates collections if they don't exist, logs status for each.
/// Safe to call multiple times (idempotent) — existing collections
/// are left untouched.
pub async fn initialize_schema_collections(client: &ArangoClient) -> Result<()> {
    info!("Initializing schema-managed ArangoDB collections...");

    for &collection in ALL_COLLECTIONS {
        match client.create_collection(collection).await {
            Ok(_) => info!("✅ Schema collection '{}' ready", collection),
            Err(e) => {
                let err_msg = e.to_string();
                // ArangoDB error 1207 = duplicate name (collection already exists)
                if err_msg.contains("duplicate") || err_msg.contains("1207") {
                    info!("📦 Schema collection '{}' already exists", collection);
                } else {
                    // Log warning but don't fail startup — partial availability
                    // is better than total failure for non-critical collections
                    tracing::warn!(
                        "⚠️  Failed to create schema collection '{}': {}",
                        collection,
                        e
                    );
                }
            }
        }
    }

    info!(
        "Schema initialization complete ({} collections managed)",
        ALL_COLLECTIONS.len()
    );
    Ok(())
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

/// Convert a document to serde_json::Value for insertion via ArangoOperations
pub fn to_document_value<T: Serialize>(doc: &T) -> Result<serde_json::Value> {
    Ok(serde_json::to_value(doc)?)
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_commodity_document_creation() {
        let doc = CommodityDocument::new("XAU".to_string(), 2350.50, 0.15);

        assert_eq!(doc.ticker, "XAU");
        assert_eq!(doc.price, 2350.50);
        assert_eq!(doc.volatility, 0.15);
        assert!(doc.key.is_none());
        assert!(doc.source.is_none());
    }

    #[test]
    fn test_commodity_document_builder() {
        let doc = CommodityDocument::new("CPO".to_string(), 850.0, 0.22)
            .with_source("yahoo_finance")
            .with_currency("USD");

        assert_eq!(doc.source, Some("yahoo_finance".to_string()));
        assert_eq!(doc.currency, Some("USD".to_string()));
    }

    #[test]
    fn test_monetary_policy_document() {
        let doc = MonetaryPolicyDocument::new(RateType::BiRate, 6.25, PolicySignal::Hold)
            .with_institution("Bank Indonesia")
            .with_previous_value(6.25);

        assert_eq!(doc.value, 6.25);
        assert_eq!(doc.signal, PolicySignal::Hold);
        assert_eq!(doc.institution, Some("Bank Indonesia".to_string()));
        assert_eq!(doc.previous_value, Some(6.25));
    }

    #[test]
    fn test_economic_indicator_document() {
        let doc = EconomicIndicatorDocument::new("cpi_yoy".to_string(), 3.2)
            .with_country("ID")
            .with_period("2026-07")
            .with_source("bps.go.id");

        assert_eq!(doc.variable, "cpi_yoy");
        assert_eq!(doc.value, 3.2);
        assert_eq!(doc.country, Some("ID".to_string()));
        assert_eq!(doc.period, Some("2026-07".to_string()));
    }

    #[test]
    fn test_market_article_document() {
        let doc = MarketArticleDocument::new(
            "IHSG Rally on BI Hold".to_string(),
            "Jakarta composite surged...".to_string(),
            vec!["BBCA".to_string(), "BBRI".to_string()],
            Sentiment::Bullish,
        )
        .with_sentiment_score(0.72)
        .with_source("cnbc_indonesia");

        assert_eq!(doc.ticker_mentions.len(), 2);
        assert_eq!(doc.sentiment, Sentiment::Bullish);
        assert_eq!(doc.sentiment_score, Some(0.72));
    }

    #[test]
    fn test_sentiment_score_clamping() {
        let doc = MarketArticleDocument::new(
            "Test".to_string(),
            "Content".to_string(),
            vec![],
            Sentiment::VeryBullish,
        )
        .with_sentiment_score(1.5); // should clamp to 1.0

        assert_eq!(doc.sentiment_score, Some(1.0));
    }

    #[test]
    fn test_document_serialization() {
        let doc = CommodityDocument::new("WTI".to_string(), 78.50, 0.30);
        let value = to_document_value(&doc).unwrap();

        assert_eq!(value["ticker"], "WTI");
        assert_eq!(value["price"], 78.50);
        assert_eq!(value["volatility"], 0.30);
        // _key should be skipped when None
        assert!(value.get("_key").is_none());
    }

    #[test]
    fn test_policy_signal_serialization() {
        let signal = PolicySignal::HawkishGuidance;
        let json = serde_json::to_string(&signal).unwrap();
        assert_eq!(json, "\"hawkish_guidance\"");
    }

    #[test]
    fn test_rate_type_serialization() {
        let rate = RateType::BiRate;
        let json = serde_json::to_string(&rate).unwrap();
        assert_eq!(json, "\"bi_rate\"");

        let custom = RateType::Other("repo_rate".to_string());
        let json = serde_json::to_string(&custom).unwrap();
        assert!(json.contains("repo_rate"));
    }

    #[test]
    fn test_all_collections_constant() {
        assert_eq!(ALL_COLLECTIONS.len(), 4);
        assert!(ALL_COLLECTIONS.contains(&"commodities"));
        assert!(ALL_COLLECTIONS.contains(&"monetary_policy"));
        assert!(ALL_COLLECTIONS.contains(&"economic_indicators"));
        assert!(ALL_COLLECTIONS.contains(&"market_articles"));
    }

    #[tokio::test]
    async fn test_initialize_schema_collections() {
        let client = crate::arangodb::ArangoClient::from_env();
        // Should not panic with mock implementation
        let result = initialize_schema_collections(&client).await;
        assert!(result.is_ok());
    }

    #[test]
    fn test_commodity_roundtrip_serialization() {
        let doc = CommodityDocument::new("NICKEL".to_string(), 16500.0, 0.45)
            .with_source("lme")
            .with_currency("USD");

        let json = serde_json::to_string(&doc).unwrap();
        let deserialized: CommodityDocument = serde_json::from_str(&json).unwrap();

        assert_eq!(deserialized.ticker, "NICKEL");
        assert_eq!(deserialized.price, 16500.0);
        assert_eq!(deserialized.source, Some("lme".to_string()));
    }
}
