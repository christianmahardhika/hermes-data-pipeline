//! Credential-free tech news collection from public RSS/Atom feeds.

use crate::collector::{CollectionDepth, SocialCollector, SocialPost, SocialSource};
use anyhow::Result;
use async_trait::async_trait;
use chrono::Utc;
use feed_rs::parser;
use hermes_common::types::IndonesianStock;
use reqwest::Client;
use std::collections::HashMap;
use tracing::warn;
use uuid::Uuid;

const FEEDS: &[(&str, &str)] = &[
    (
        "ArsTechnica",
        "https://feeds.arstechnica.com/arstechnica/technology-lab",
    ),
    ("TheRegister", "https://www.theregister.com/headlines.atom"),
    ("Lobsters", "https://lobste.rs/rss"),
];

pub struct RssCollector {
    client: Client,
}

impl RssCollector {
    pub fn new() -> Self {
        Self {
            client: Client::builder()
                .user_agent("HermesDataPipeline/1.0")
                .build()
                .expect("static RSS client configuration is valid"),
        }
    }

    async fn fetch_feed(&self, source: &str, url: &str, limit: usize) -> Result<Vec<SocialPost>> {
        let bytes = self
            .client
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        let feed = parser::parse(&bytes[..])?;
        let now = Utc::now();
        Ok(feed
            .entries
            .into_iter()
            .take(limit)
            .filter_map(|entry| {
                let title = entry.title?.content;
                let url = entry.links.first()?.href.clone();
                let published_at = entry.published.or(entry.updated).unwrap_or(now);
                let content = entry
                    .summary
                    .map(|summary| summary.content)
                    .unwrap_or_default();
                let mut metadata = HashMap::new();
                metadata.insert("platform".to_string(), "rss".to_string());
                metadata.insert("feed".to_string(), source.to_string());
                Some(SocialPost {
                    id: format!("rss_{}", Uuid::new_v4()),
                    source: SocialSource::Rss,
                    title,
                    content,
                    author: entry
                        .authors
                        .first()
                        .map(|a| a.name.clone())
                        .unwrap_or_default(),
                    url,
                    published_at,
                    score: None,
                    comments_count: None,
                    metadata,
                    indonesian_stocks: Vec::<IndonesianStock>::new(),
                    embedding_id: None,
                })
            })
            .collect())
    }
}

impl Default for RssCollector {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl SocialCollector for RssCollector {
    async fn collect_by_topics(
        &self,
        topics: &[String],
        depth: CollectionDepth,
    ) -> Result<Vec<SocialPost>> {
        let per_feed = match depth {
            CollectionDepth::Quick => 3,
            CollectionDepth::Medium => 10,
            CollectionDepth::Deep => 25,
        };
        let mut posts = Vec::new();
        for (source, url) in FEEDS {
            match self.fetch_feed(source, url, per_feed).await {
                Ok(mut items) => posts.append(&mut items),
                Err(error) => warn!(source, %error, "RSS source unavailable; continuing"),
            }
        }
        if topics.is_empty() {
            return Ok(posts);
        }
        Ok(posts
            .into_iter()
            .filter(|post| {
                let text = format!("{} {}", post.title, post.content).to_lowercase();
                topics
                    .iter()
                    .any(|topic| text.contains(&topic.to_lowercase()))
            })
            .collect())
    }

    fn source(&self) -> SocialSource {
        SocialSource::Rss
    }

    async fn health_check(&self) -> Result<bool> {
        Ok(self
            .client
            .get(FEEDS[0].1)
            .send()
            .await?
            .status()
            .is_success())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feed_catalog_is_public_and_credential_free() {
        assert_eq!(FEEDS.len(), 3);
        assert!(FEEDS.iter().all(|(_, url)| url.starts_with("https://")));
    }
}
