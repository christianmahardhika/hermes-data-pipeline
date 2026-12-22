//! Storage layer - stub for compilation
//! Full implementation lives in arangodb and unlimited modules
//! idx-analyst doesn't use these, so they're no-op stubs

use anyhow::Result;
use chrono::{DateTime, Utc};

/// Database connection wrapper
pub struct Database {
    db_path: String,
}

impl Database {
    pub fn open(path: &str) -> Result<Self> {
        Ok(Self {
            db_path: path.to_string(),
        })
    }

    pub fn insert_raw(&self, _raw_feed: &RawFeed) -> Result<()> {
        Ok(())
    }

    pub fn record_feed_success(&self, _feed_name: &str) -> Result<()> {
        Ok(())
    }

    pub fn record_feed_failure(&self, _feed_name: &str, _error: &str) -> Result<()> {
        Ok(())
    }

    pub fn get_pending_raw(&self, _limit: i64) -> Result<Vec<RawFeed>> {
        Ok(Vec::new())
    }

    pub fn update_raw_status(&self, _id: String, _status: &str) -> Result<()> {
        Ok(())
    }

    pub fn get_pending_cleaned(&self, _limit: i64) -> Result<Vec<(CleanedArticle, Option<String>)>> {
        Ok(Vec::new())
    }

    pub fn insert_labeled(&self, _labeled: &LabeledArticle) -> Result<()> {
        Ok(())
    }

    pub fn record_parse_error(&self, _raw_id: String, _error: &str) -> Result<()> {
        Ok(())
    }

    pub fn get_circuit_state(
        &self,
        _feed_name: &str,
    ) -> Result<Option<(i32, Option<String>, i64)>> {
        Ok(None)
    }

    pub fn set_circuit_open(
        &self,
        _feed_name: &str,
        _until: &str,
        _backoff_secs: i64,
    ) -> Result<()> {
        Ok(())
    }

    pub fn reset_circuit(&self, _feed_name: &str) -> Result<()> {
        Ok(())
    }

    pub fn hash_exists(&self, _hash: &str) -> Result<bool> {
        Ok(false)
    }

    pub fn insert_cleaned(&self, _cleaned: &CleanedArticle) -> Result<()> {
        Ok(())
    }

    pub fn get_pending_embed(
        &self,
        _limit: usize,
    ) -> Result<Vec<(CleanedArticle, LabeledArticle)>> {
        Ok(Vec::new())
    }

    pub fn mark_ingested(&self, _ids: &[String], _collection: Option<&str>) -> Result<()> {
        Ok(())
    }

    pub fn prune_ingested(&self) -> Result<usize> {
        Ok(0)
    }

    pub fn get_stale_sources(&self, _stale_hours: i32) -> Result<Vec<(String, String)>> {
        Ok(Vec::new())
    }

    pub fn get_error_counts(&self, _last_hours: i32) -> Result<Vec<(String, i32)>> {
        Ok(Vec::new())
    }

    pub fn get_unhealthy_feeds(&self, _limit: usize) -> Result<Vec<String>> {
        Ok(Vec::new())
    }
}

/// Raw feed record
#[derive(Debug, Clone)]
pub struct RawFeed {
    pub id: Option<String>,
    pub feed_name: String,
    pub raw_content: String,
    pub content_type: String,
    pub fetched_at: DateTime<Utc>,
    pub status: String,
    pub retry_count: i32,
}

/// Cleaned article
#[derive(Debug, Clone)]
pub struct CleanedArticle {
    pub id: Option<String>,
    pub raw_id: String,
    pub title: String,
    pub content: String,
    pub url: String,
    pub source: String,
    pub published_at: DateTime<Utc>,
    pub text: String,
    pub content_hash: String,
    pub cleaned_at: DateTime<Utc>,
}

/// Labeled article with all required fields
#[derive(Debug, Clone)]
pub struct LabeledArticle {
    pub id: Option<String>,
    pub cleaned_id: String,
    pub sentiment: String,
    pub sentiment_score: f32,
    pub news_type: String,
    pub news_subtype: String,
    pub events: Vec<String>,
    pub actors: Vec<String>,
    pub relations: Vec<String>,
    pub context: String,
    pub labels: Vec<String>,
    pub pattern_match: String,
    pub investment_signal: String,
    pub labeled_at: DateTime<Utc>,
    pub labeled_by: String,
}
