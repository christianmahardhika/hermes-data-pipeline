use anyhow::{Context, Result};
use serde::Serialize;
use std::{path::Path, process::Command};

#[derive(Debug, Serialize, Clone)]
pub struct RawRow {
    pub label: String,
    pub value: f64,
    pub period: String,
    pub unit: String,
    pub page: usize,
    pub location: String,
    pub metric: String,
    pub scope: String,
    pub scale: f64,
    pub normalized: f64,
    pub evidence: String,
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum StmtKind {
    BalanceSheet,
    IncomeStatement,
    CashFlow,
}

fn numbers(s: &str, allow_decimal_comma: bool) -> Vec<f64> {
    let mut out = Vec::new();
    for token in s.split_whitespace() {
        if !allow_decimal_comma && token.ends_with(',') {
            continue;
        }
        let t = token.trim_matches(|c: char| c == '(' || c == ')' || c == ',' || c == ';');
        if t.is_empty()
            || !t.chars().any(|c| c.is_ascii_digit())
            || !t
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.' || c == ',' || c == '-')
        {
            continue;
        }
        if t.contains(',') {
            if !allow_decimal_comma {
                // On Indonesian non-per-share lines, comma-separated digits like "4,26" or "23,36" are Note references.
                continue;
            }
            let comma_count = t.chars().filter(|&c| c == ',').count();
            let after_comma = t.rsplit(',').next().unwrap_or("");
            if comma_count > 1 || after_comma.len() > 2 || after_comma.is_empty() {
                continue;
            }
        }
        let neg = t.starts_with('-') || (token.starts_with('(') && token.ends_with(')'));
        let clean = t.replace('.', "").replace(',', ".");
        if let Ok(mut v) = clean.parse::<f64>() {
            if neg && v > 0.0 {
                v = -v;
            }
            out.push(v);
        }
    }
    out
}

fn extract_pair(s: &str, allow_decimal_comma: bool, notes_on_left: bool) -> Option<[f64; 2]> {
    let vals = numbers(s, allow_decimal_comma);
    match vals.len() {
        2 => Some([vals[0], vals[1]]),
        3 => {
            if notes_on_left && vals[0].abs() < 200.0 {
                Some([vals[1], vals[2]])
            } else if !notes_on_left && vals[1].abs() < 200.0 {
                Some([vals[0], vals[2]])
            } else {
                None
            }
        }
        _ => None,
    }
}

fn detect_years(lines: &[&str]) -> Option<([String; 2], bool)> {
    let mut prev_has_notes_left = false;
    for l in lines.iter().take(16) {
        let low = l.to_ascii_lowercase();
        let years: Vec<String> = l
            .split(|c: char| !c.is_ascii_digit())
            .filter(|tok| tok.len() == 4 && (tok.starts_with("20") || tok.starts_with("19")))
            .map(|s| s.to_string())
            .collect();
        if years.len() == 2 && years[0] != years[1] {
            let notes_pos = low.find("notes").or_else(|| low.find("catatan"));
            let y0_pos = low.find(&years[0]).unwrap_or(usize::MAX);
            let notes_on_left = match notes_pos {
                Some(p) => p < y0_pos,
                None => prev_has_notes_left,
            };
            return Some(([years[0].clone(), years[1].clone()], notes_on_left));
        }
        prev_has_notes_left = low.starts_with("catatan") || low.starts_with("notes");
    }
    None
}

fn detect_unit(header: &str) -> Option<(&'static str, f64)> {
    if header.contains("ribuan rupiah") || header.contains("thousands of rupiah") {
        Some(("thousand IDR", 1_000.0))
    } else if header.contains("jutaan rupiah") || header.contains("millions of rupiah") {
        Some(("million IDR", 1_000_000.0))
    } else if header.contains("dalam rupiah") || header.contains("expressed in rupiah") {
        Some(("IDR", 1.0))
    } else {
        None
    }
}

pub fn extract(input: &Path) -> Result<Vec<RawRow>> {
    extract_bytes(&std::fs::read(input)?)
}

pub fn extract_bytes(bytes: &[u8]) -> Result<Vec<RawRow>> {
    use std::io::Write;
    use std::process::Stdio;
    anyhow::ensure!(
        bytes.starts_with(b"%PDF-") && bytes.windows(5).rev().take(1024).any(|w| w == b"%%EOF"),
        "invalid or truncated PDF"
    );
    let mut child = Command::new("pdftotext")
        .args(["-layout", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("pdftotext")?;
    let mut stdin = child.stdin.take().unwrap();
    let output = std::thread::scope(|s| -> Result<_> {
        let writer = s.spawn(move || stdin.write_all(bytes));
        let out = child.wait_with_output()?;
        writer
            .join()
            .map_err(|_| anyhow::anyhow!("PDF input error"))??;
        Ok(out)
    })?;
    anyhow::ensure!(output.status.success(), "invalid PDF");

    let mut rows = Vec::new();
    let mut seen_net_income_parent = false;

    for (i, page) in std::str::from_utf8(&output.stdout)?
        .split('\u{c}')
        .enumerate()
    {
        let lines: Vec<_> = page
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if lines.is_empty() {
            continue;
        }
        let header = lines
            .iter()
            .take(12)
            .copied()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();

        // Skip notes, auditor reports, and equity-change tables
        if header.contains("catatan atas laporan keuangan")
            || header.contains("notes to the consolidated")
            || header.contains("laporan auditor independen")
            || header.contains("laporan perubahan ekuitas")
            || header.contains("statement of changes in equity")
        {
            continue;
        }
        if !header.contains("konsolidasian") && !header.contains("consolidated") {
            continue;
        }

        let stmt = if header.contains("laporan posisi keuangan")
            || header.contains("statement of financial position")
        {
            StmtKind::BalanceSheet
        } else if header.contains("laporan laba rugi")
            || header.contains("statement of profit or loss")
        {
            StmtKind::IncomeStatement
        } else if header.contains("laporan arus kas")
            || header.contains("statement of cash flows")
        {
            StmtKind::CashFlow
        } else {
            continue;
        };

        let Some((unit, scale)) = detect_unit(&header) else {
            continue;
        };
        let Some((years, notes_on_left)) = detect_years(&lines) else {
            continue;
        };

        let mut prev2 = String::new();
        let mut prev1 = String::new();

        for (j, line) in lines.iter().enumerate() {
            let l = line.to_ascii_lowercase();
            let p2 = std::mem::replace(&mut prev2, prev1.clone());
            let p1 = std::mem::replace(&mut prev1, l.clone());
            let win = format!("{p2} {p1} {l}");

            let metric = match stmt {
                StmtKind::BalanceSheet => {
                    if (l.starts_with("jumlah aset") || l.starts_with("total aset"))
                        && l.ends_with("total assets")
                        && !l.contains("lancar")
                        && !l.contains("current")
                    {
                        "total_assets"
                    } else if (l.starts_with("jumlah liabilitas")
                        || l.starts_with("total liabilitas"))
                        && l.ends_with("total liabilities")
                        && !l.contains("jangka")
                        && !l.contains("ekuitas")
                        && !l.contains("equity")
                    {
                        "total_liabilities"
                    } else if (l.starts_with("jumlah ekuitas") || l.starts_with("total ekuitas"))
                        && l.ends_with("total equity")
                        && !l.contains("liabilitas")
                        && !l.contains("liabilities")
                        && !l.contains("induk")
                        && !l.contains("parent")
                    {
                        "total_equity"
                    } else if (l.contains("total dana syirkah")
                        || (p1.contains("total dana syirkah") && l.starts_with("temporer")))
                        && win.contains("temporary")
                        && win.contains("syirkah funds")
                    {
                        "temporary_syirkah_funds"
                    } else if l.starts_with("kas dan setara kas")
                        || l.starts_with("kas dan bank")
                    {
                        "cash_and_equivalents"
                    } else {
                        continue;
                    }
                }
                StmtKind::IncomeStatement => {
                    if (l.starts_with("penjualan bersih")
                        || l.starts_with("penjualan neto")
                        || (l.starts_with("pendapatan")
                            && !l.contains("bunga")
                            && !l.contains("keuangan")
                            && !l.contains("lain")
                            && !l.contains("asuransi")
                            && !l.contains("syariah"))
                        || (p1.starts_with("pendapatan dari kontrak")
                            && l.starts_with("dengan pelanggan")))
                        && (l.ends_with("net sales")
                            || l.ends_with("revenues")
                            || l.ends_with("revenue")
                            || win.contains("revenue"))
                    {
                        "revenue"
                    } else if (p1.contains("total pendapatan bunga dan")
                        || l.starts_with("total pendapatan bunga dan"))
                        && l.contains("pendapatan syariah")
                    {
                        // Bank top-line interest + sharia income (e.g. BMRI)
                        "revenue"
                    } else if l.starts_with("laba bruto") || l.starts_with("laba kotor") {
                        "gross_profit"
                    } else if l.starts_with("laba usaha") || l.starts_with("laba operasional") {
                        "operating_profit"
                    } else if !seen_net_income_parent
                        && (l.starts_with("pemilik entitas induk")
                            || (p1.contains("pemilik entitas induk")
                                && l.contains("parent entity")))
                    {
                        "net_income_parent"
                    } else if (win.contains("laba per saham")
                        || win.contains("laba bersih per saham")
                        || win.contains("earnings per share"))
                        && (l.contains("pemilik entitas induk")
                            || l.contains("rupiah penuh")
                            || l.contains("angka penuh")
                            || l.contains("nilai penuh")
                            || l.contains("full amount"))
                    {
                        "eps_basic"
                    } else {
                        continue;
                    }
                }
                StmtKind::CashFlow => {
                    if (p1.contains("diperoleh dari")
                        || p1.contains("digunakan untuk")
                        || p1.contains("net cash")
                        || l.contains("diperoleh dari")
                        || l.contains("digunakan untuk"))
                        && (l.starts_with("aktivitas operasi")
                            || l.starts_with("aktivitas operasional")
                            || l.contains("dari aktivitas operasi")
                            || l.contains("untuk) aktivitas operasi"))
                        && win.contains("operating activit")
                    {
                        "cfo"
                    } else if l.starts_with("perolehan aset tetap")
                        || l.starts_with("pembelian aset tetap")
                    {
                        "capex"
                    } else if l.starts_with("pembayaran dividen kas")
                        || l.starts_with("dividen kas")
                    {
                        "dividends_paid"
                    } else {
                        continue;
                    }
                }
            };

            let allow_dec = metric == "eps_basic";
            let Some(vals) = extract_pair(line, allow_dec, notes_on_left) else {
                continue;
            };

            if metric == "net_income_parent" {
                seen_net_income_parent = true;
            }

            let (row_unit, row_scale) = if metric == "eps_basic" {
                ("IDR", 1.0)
            } else {
                (unit, scale)
            };

            for (year, value) in years.iter().zip(vals) {
                let location = format!("page {} nonempty line {}", i + 1, j + 1);
                rows.push(RawRow {
                    label: line.to_string(),
                    value,
                    period: format!("FY{year}"),
                    unit: row_unit.into(),
                    page: i + 1,
                    evidence: format!("{location} {year}: {line}"),
                    location,
                    metric: metric.into(),
                    scope: "consolidated".into(),
                    scale: row_scale,
                    normalized: value * row_scale,
                });
            }
        }
    }

    anyhow::ensure!(!rows.is_empty(), "no supported consolidated statements");
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_localized_numbers() {
        assert_eq!(numbers("(1.234,56)", true), vec![-1234.56]);
        assert_eq!(numbers("2.914.327.066.752  20  2.632.310.100.626", false), vec![2914327066752.0, 20.0, 2632310100626.0]);
        assert_eq!(numbers("377.944.854.422  4,26  391.886.874.111", false), vec![377944854422.0, 391886874111.0]);
        assert_eq!(extract_pair("55,93  24  59,21", true, false), Some([55.93, 59.21]));
        assert_eq!(extract_pair("32  53,41  64,66", true, true), Some([53.41, 64.66]));
    }
}
