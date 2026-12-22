/// hermes-economic: Economic Intelligence Service
/// 
/// Comprehensive economic data collection and analysis for Indonesian markets.
/// Tracks commodities (Nickel, Coal, CPO), BI Rate, and stock correlations.

pub mod commodity;
pub mod correlation;
pub mod correlation_engine;
pub mod indicators;
pub mod bi_rate;
pub mod bps_integration;

pub use commodity::{CommodityTracker, CommodityType, CommodityPrice};
pub use correlation::{CorrelationMatrix, PortfolioCorrelation};
pub use correlation_engine::{CorrelationEngine, CorrelationResult, CorrelationEngineConfig};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use chrono::{DateTime, Utc};

/// Economic intelligence system configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EconomicConfig {
    pub commodity_sources: Vec<String>,
    pub bi_rate_endpoint: String,
    pub correlation_window_days: u32,
    pub update_frequency_minutes: u32,
}

impl Default for EconomicConfig {
    fn default() -> Self {
        Self {
            commodity_sources: vec![
                "https://api.metals-api.com".to_string(),
                "https://api.marketdata.app".to_string(),
                "https://api.alphavantage.co".to_string(),
            ],
            bi_rate_endpoint: "https://api.bi.go.id/v2".to_string(),
            correlation_window_days: 30,
            update_frequency_minutes: 30,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    
    #[test]
    fn test_economic_config_default() {
        let config = EconomicConfig::default();
        assert!(!config.commodity_sources.is_empty());
        assert!(config.bi_rate_endpoint.contains("bi.go.id"));
        assert_eq!(config.correlation_window_days, 30);
    }
}
