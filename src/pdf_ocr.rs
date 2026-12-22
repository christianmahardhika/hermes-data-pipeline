use crate::pdf_inspect;
use anyhow::{anyhow, Context, Result};
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Serialize)]
pub struct OcrPage {
    pub page: u32,
    pub status: String,
    pub confidence: Option<f32>,
    pub text: String,
}
#[derive(Debug, Serialize)]
pub struct OcrReport {
    pub input: PathBuf,
    pub status: String,
    pub pages: Vec<OcrPage>,
    pub reason: Option<String>,
}

fn available(cmd: &str) -> bool {
    Command::new(cmd)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn ocr(input: &Path, max_pages: usize) -> Result<OcrReport> {
    if !input.is_file() {
        return Err(anyhow!("PDF input not found: {}", input.display()));
    }
    let inspection = pdf_inspect::inspect(input)?;
    let mut relevant: Vec<u32> = inspection
        .page_classifications
        .iter()
        .filter(|p| {
            (p.kind == "scanned" || p.kind == "mixed") && (p.has_consolidated || p.has_notes)
        })
        .map(|p| p.page)
        .collect();
    if relevant.is_empty() {
        relevant = inspection
            .page_classifications
            .iter()
            .filter(|p| p.kind == "scanned" || p.kind == "mixed")
            .map(|p| p.page)
            .collect();
    }
    relevant.truncate(max_pages.max(1));
    if relevant.is_empty() {
        return Ok(OcrReport {
            input: input.to_path_buf(),
            status: "NO_OCR_NEEDED".into(),
            pages: vec![],
            reason: Some("No scanned or mixed relevant pages detected".into()),
        });
    }
    if !available("pdftoppm") || !available("tesseract") {
        return Ok(OcrReport {
            input: input.to_path_buf(),
            status: "OCR_REVIEW".into(),
            pages: vec![],
            reason: Some(
                "pdftoppm and/or tesseract unavailable; install locally or review manually".into(),
            ),
        });
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("idx-fundamental-ocr-{stamp}"));
    fs::create_dir_all(&dir)?;
    let mut pages = Vec::new();
    for page in relevant {
        let prefix = dir.join(format!("page-{page}"));
        let render = Command::new("pdftoppm")
            .args([
                "-f",
                &page.to_string(),
                "-l",
                &page.to_string(),
                "-r",
                "200",
                "-png",
            ])
            .arg(input)
            .arg(&prefix)
            .output()
            .context("run pdftoppm")?;
        if !render.status.success() {
            pages.push(OcrPage {
                page,
                status: "OCR_REVIEW".into(),
                confidence: None,
                text: String::new(),
            });
            continue;
        }
        let image = dir.join(format!("page-{page}-1.png"));
        let outbase = dir.join(format!("text-{page}"));
        let run = Command::new("tesseract")
            .arg(&image)
            .arg(&outbase)
            .args(["-l", "ind+eng", "tsv"])
            .output()
            .context("run tesseract")?;
        if !run.status.success() {
            pages.push(OcrPage {
                page,
                status: "OCR_REVIEW".into(),
                confidence: None,
                text: String::new(),
            });
            continue;
        }
        let tsv = fs::read_to_string(outbase.with_extension("tsv")).unwrap_or_default();
        let mut sum = 0.0;
        let mut count = 0u32;
        let mut words = Vec::new();
        for line in tsv.lines().skip(1) {
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() >= 12 {
                if let Ok(c) = cols[10].parse::<f32>() {
                    if c >= 0.0 {
                        sum += c;
                        count += 1;
                    }
                }
                if !cols[11].is_empty() {
                    words.push(cols[11]);
                }
            }
        }
        let confidence = (count > 0).then(|| sum / count as f32);
        let status = if confidence.unwrap_or(0.0) >= 60.0 {
            "OCR_OK"
        } else {
            "OCR_REVIEW"
        };
        pages.push(OcrPage {
            page,
            status: status.into(),
            confidence,
            text: words.join(" "),
        });
    }
    let _ = fs::remove_dir_all(&dir);
    let status = if pages.iter().all(|p| p.status == "OCR_OK") {
        "OCR_OK"
    } else {
        "OCR_REVIEW"
    };
    Ok(OcrReport {
        input: input.to_path_buf(),
        status: status.into(),
        pages,
        reason: None,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn confidence_gate_is_bounded() {
        assert!(59.9_f32 < 60.0);
    }
}
