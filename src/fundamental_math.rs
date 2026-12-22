//! Deterministic period, price-action, valuation, and Kontrak scanner v1 calculations.
//! Network adapters must normalize source rows into these types before calling this module.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PeriodKind {
    Fy,
    Ytd,
    Quarter,
    Ttm,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DurationFact {
    pub period_end: i32,
    pub months: u8,
    pub value: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TtmResult {
    pub value: f64,
    pub period_end: i32,
}

/// TTM = prior FY + current YTD - comparable prior YTD. All rows must share a basis.
pub fn ttm(
    prior_fy: DurationFact,
    current_ytd: DurationFact,
    prior_ytd: DurationFact,
) -> Option<TtmResult> {
    if prior_fy.months != 12
        || current_ytd.months == 0
        || current_ytd.months > 12
        || prior_ytd.months != current_ytd.months
        || current_ytd.period_end <= prior_ytd.period_end
    {
        return None;
    }
    Some(TtmResult {
        value: prior_fy.value + current_ytd.value - prior_ytd.value,
        period_end: current_ytd.period_end,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PriceBar {
    pub date: i32,
    pub close: f64,
    pub adjusted_close: Option<f64>,
    pub split_factor: f64,
}

pub fn adjusted_price(bar: PriceBar) -> Option<f64> {
    let p = bar.adjusted_close.unwrap_or(bar.close);
    (p.is_finite() && p > 0.0 && bar.split_factor.is_finite() && bar.split_factor > 0.0)
        .then_some(p)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Dividend {
    pub ex_date: i32,
    pub amount: f64,
    pub special: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DividendEvent {
    pub ex_date: i32,
    pub amount: f64,
    pub special: bool,
    pub fy_year: i32,
    /// True when the final dividend announcement states the full-year total (already includes interim).
    pub is_final_total: bool,
}

pub fn trailing_dps(dividends: &[Dividend], as_of: i32) -> Option<f64> {
    let start = as_of.checked_sub(10000)?; // YYYYMMDD approximation; adapters should pre-normalize dates.
    let total: f64 = dividends
        .iter()
        .filter(|d| d.ex_date > start && d.ex_date <= as_of && d.amount.is_finite() && d.amount >= 0.0)
        .map(|d| d.amount)
        .sum();
    (!dividends.is_empty() && total.is_finite()).then_some(total)
}

/// Annual FY DPS without double-counting when a final dividend states the full-year total.
/// Excludes special dividends from regular FY DPS and returns `(regular_dps, special_dps)`.
pub fn fy_dps_no_double_count(events: &[DividendEvent], fy_year: i32, as_of: i32) -> (Option<f64>, f64) {
    let regular: Vec<&DividendEvent> = events
        .iter()
        .filter(|e| e.fy_year == fy_year && e.ex_date <= as_of && !e.special && e.amount.is_finite() && e.amount >= 0.0)
        .collect();
    let special: f64 = events
        .iter()
        .filter(|e| e.fy_year == fy_year && e.ex_date <= as_of && e.special && e.amount.is_finite() && e.amount >= 0.0)
        .map(|e| e.amount)
        .sum();
    if regular.is_empty() {
        return (None, special);
    }
    if let Some(final_total) = regular.iter().rev().find(|e| e.is_final_total) {
        return (Some(final_total.amount), special);
    }
    let sum: f64 = regular.iter().map(|e| e.amount).sum();
    (Some(sum), special)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Ratios {
    pub per: Option<f64>,
    pub pbv: Option<f64>,
    pub dividend_yield: Option<f64>,
    pub payout: Option<f64>,
    pub roe: Option<f64>,
    pub der: Option<f64>,
}

pub fn is_financial_sector(sector: &str) -> bool {
    matches!(
        sector.to_ascii_lowercase().as_str(),
        "bank" | "banks" | "finance" | "financials" | "banking"
    )
}

pub fn ratios(
    price: f64,
    eps: Option<f64>,
    bvps: Option<f64>,
    dps: Option<f64>,
    net_income: Option<f64>,
    equity_avg: Option<f64>,
    debt: Option<f64>,
    sector: &str,
) -> Ratios {
    let positive = |x: Option<f64>| x.filter(|v| v.is_finite() && *v > 0.0);
    let p = positive(Some(price));
    Ratios {
        per: p
            .zip(eps)
            .and_then(|(p, e)| (e.is_finite() && e > 0.0).then_some(p / e)),
        pbv: p
            .zip(bvps)
            .and_then(|(p, b)| (b.is_finite() && b > 0.0).then_some(p / b)),
        dividend_yield: p
            .zip(dps)
            .and_then(|(p, d)| (d.is_finite() && d >= 0.0).then_some(d / p)),
        payout: dps
            .zip(eps)
            .and_then(|(d, e)| (e.is_finite() && e > 0.0 && d.is_finite() && d >= 0.0).then_some(d / e)),
        roe: net_income
            .zip(equity_avg)
            .and_then(|(n, e)| (e.is_finite() && e > 0.0).then_some(n / e)),
        der: if is_financial_sector(sector) {
            None
        } else {
            debt.zip(equity_avg)
                .and_then(|(d, e)| (e.is_finite() && e > 0.0 && d.is_finite() && d >= 0.0).then_some(d / e))
        },
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChristianScreenResult {
    pub score: u8,
    pub max_score: u8,
    pub status: String, // "candidate" | "monitor" | "reject" | "partial"
    pub dividend_gate: bool,
    pub der_waived: bool,
    pub flags: Vec<String>,
    pub reasons: Vec<String>,
}

/// Kontrak scanner v1 (Christian):
/// PER < 15, PBV < 2, DY > 3%, ROE > 10%, DER < 1 (waived for bank/finance -> /4, no free point).
/// Missing required metrics -> "partial" (never ranked). Negative/invalid denominators never pass.
pub fn christian_screen(r: Ratios, sector: &str) -> ChristianScreenResult {
    let der_waived = is_financial_sector(sector);
    let max_score: u8 = if der_waived { 4 } else { 5 };
    let mut flags = Vec::new();
    let mut reasons = Vec::new();

    if der_waived {
        flags.push("der_waived_financial_sector".into());
    }

    let missing_core = r.per.is_none()
        || r.pbv.is_none()
        || r.dividend_yield.is_none()
        || r.roe.is_none()
        || (!der_waived && r.der.is_none());

    if let Some(p) = r.payout {
        if p > 1.0 {
            flags.push("payout_over_100".into());
        }
    }

    let dividend_gate = matches!((r.dividend_yield, r.payout), (Some(dy), Some(po)) if dy > 0.0 && (0.0..=0.80).contains(&po));

    if missing_core {
        flags.push("missing_data".into());
        return ChristianScreenResult {
            score: 0,
            max_score,
            status: "partial".into(),
            dividend_gate,
            der_waived,
            flags,
            reasons: vec!["required valuation/ratio inputs incomplete; not ranked".into()],
        };
    }

    let mut score = 0u8;
    if r.per.is_some_and(|v| v > 0.0 && v < 15.0) {
        score += 1;
        reasons.push("PER < 15: pass".into());
    } else {
        reasons.push("PER < 15: fail".into());
    }
    if r.pbv.is_some_and(|v| v > 0.0 && v < 2.0) {
        score += 1;
        reasons.push("PBV < 2: pass".into());
    } else {
        reasons.push("PBV < 2: fail".into());
    }
    if r.dividend_yield.is_some_and(|v| v > 0.03) {
        score += 1;
        reasons.push("DY > 3%: pass".into());
    } else {
        reasons.push("DY > 3%: fail".into());
    }
    if r.roe.is_some_and(|v| v > 0.10) {
        score += 1;
        reasons.push("ROE > 10%: pass".into());
    } else {
        reasons.push("ROE > 10%: fail".into());
    }
    if !der_waived {
        if r.der.is_some_and(|v| v >= 0.0 && v < 1.0) {
            score += 1;
            reasons.push("DER < 1: pass".into());
        } else {
            reasons.push("DER < 1: fail".into());
        }
    }

    let status = if (!der_waived && score >= 4) || (der_waived && score >= 3) {
        "candidate"
    } else if (!der_waived && score == 3) || (der_waived && score == 2) {
        "monitor"
    } else {
        "reject"
    };

    ChristianScreenResult {
        score,
        max_score,
        status: status.into(),
        dividend_gate,
        der_waived,
        flags,
        reasons,
    }
}

/// Buffett lokal regression preset:
/// `enforce_der = true` matches `debate_screen.py` (ROE >= 15%, DY >= 3%, DER <= 1 if non-bank).
/// `enforce_der = false` reproduces `screen_debate.py` (DER not enforced).
pub fn buffett_local_pass(r: Ratios, sector: &str, enforce_der: bool) -> Option<bool> {
    let roe = r.roe?;
    let dy = r.dividend_yield?;
    let base = roe >= 0.15 && dy >= 0.03;
    if !enforce_der || is_financial_sector(sector) {
        Some(base)
    } else {
        let der = r.der?;
        Some(base && der <= 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ttm_subtracts_comparable_ytd() {
        assert_eq!(
            ttm(
                DurationFact { period_end: 2024, months: 12, value: 100. },
                DurationFact { period_end: 202509, months: 9, value: 80. },
                DurationFact { period_end: 202409, months: 9, value: 60. }
            )
            .unwrap()
            .value,
            120.
        );
    }
    #[test]
    fn rejects_mismatched_periods() {
        assert!(ttm(
            DurationFact { period_end: 2024, months: 12, value: 1. },
            DurationFact { period_end: 2025, months: 6, value: 1. },
            DurationFact { period_end: 2024, months: 3, value: 1. }
        )
        .is_none());
    }
    #[test]
    fn rejects_loss_for_per_and_payout() {
        let r = ratios(100., Some(-2.), Some(50.), Some(3.), Some(-5.), Some(20.), Some(4.), "industrial");
        assert!(r.per.is_none() && r.payout.is_none());
        let sc = christian_screen(r, "industrial");
        assert_eq!(sc.status, "partial");
        assert!(!sc.dividend_gate);
    }
    #[test]
    fn bank_der_is_waived_and_scored_out_of_4() {
        let r = ratios(5000., Some(603.23), Some(3500.), Some(300.), Some(56.0), Some(327.0), Some(2212.0), "bank");
        assert!(r.der.is_none());
        let sc = christian_screen(r, "bank");
        assert_eq!(sc.max_score, 4);
        assert!(sc.der_waived);
        assert_eq!(sc.score, 4);
        assert_eq!(sc.status, "candidate");
        assert!(sc.dividend_gate);
    }
    #[test]
    fn split_and_stale_prices_are_guarded() {
        assert!(adjusted_price(PriceBar { date: 20250101, close: 0., adjusted_close: None, split_factor: 2. }).is_none());
        assert_eq!(adjusted_price(PriceBar { date: 20250101, close: 100., adjusted_close: Some(50.), split_factor: 2. }), Some(50.));
    }
    #[test]
    fn dividend_no_double_count_and_special_separation() {
        let events = [
            DividendEvent { ex_date: 20251201, amount: 25.0, special: false, fy_year: 2025, is_final_total: false },
            DividendEvent { ex_date: 20260515, amount: 75.0, special: false, fy_year: 2025, is_final_total: true },
            DividendEvent { ex_date: 20260515, amount: 15.0, special: true, fy_year: 2025, is_final_total: false },
        ];
        let (reg, spec) = fy_dps_no_double_count(&events, 2025, 20260601);
        assert_eq!(reg, Some(75.0)); // Not 25 + 75 = 100!
        assert_eq!(spec, 15.0);
    }
    #[test]
    fn buffett_local_regression_der_enforcement() {
        let r = ratios(1000., Some(100.), Some(600.), Some(40.), Some(18.), Some(100.), Some(150.), "industrial");
        assert_eq!(buffett_local_pass(r, "industrial", true), Some(false));
        assert_eq!(buffett_local_pass(r, "industrial", false), Some(true));
    }
    #[test]
    fn payout_over_100_still_displays_and_flags() {
        let r = ratios(1000., Some(50.), Some(800.), Some(60.), Some(10.), Some(80.), Some(20.), "industrial");
        let sc = christian_screen(r, "industrial");
        assert!(sc.flags.contains(&"payout_over_100".to_string()));
        assert!(!sc.dividend_gate);
    }
}
