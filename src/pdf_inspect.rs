use anyhow::{anyhow, Context, Result};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Serialize)]
pub struct PageClassification {
    pub page: u32,
    pub kind: String,
    pub text_chars: usize,
    pub has_consolidated: bool,
    pub has_notes: bool,
    pub languages: Vec<String>,
}
#[derive(Debug, Serialize)]
pub struct PdfInspection {
    pub input: PathBuf,
    pub pages: u32,
    pub pdfinfo: String,
    pub page_classifications: Vec<PageClassification>,
    pub summary: Summary,
}
#[derive(Debug, Serialize)]
pub struct Summary {
    pub digital_pages: u32,
    pub scanned_pages: u32,
    pub mixed_pages: u32,
    pub consolidated_statement_pages: Vec<u32>,
    pub notes_pages: Vec<u32>,
    pub id_pages: Vec<u32>,
    pub en_pages: Vec<u32>,
}

pub fn inspect(input: &Path) -> Result<PdfInspection> {
    if !input.is_file() {
        return Err(anyhow!("PDF input not found: {}", input.display()));
    }
    let info = Command::new("pdfinfo")
        .arg(input)
        .output()
        .context("run pdfinfo")?;
    if !info.status.success() {
        return Err(anyhow!(
            "pdfinfo failed: {}",
            String::from_utf8_lossy(&info.stderr).trim()
        ));
    }
    let info_text = String::from_utf8_lossy(&info.stdout).into_owned();
    let pages = info_text
        .lines()
        .find_map(|l| l.strip_prefix("Pages:").and_then(|v| v.trim().parse().ok()))
        .ok_or_else(|| anyhow!("pdfinfo did not report page count"))?;
    let mut all = Vec::with_capacity(pages as usize);
    for page in 1..=pages {
        let out = Command::new("pdftotext")
            .args(["-f", &page.to_string(), "-l", &page.to_string(), "-layout"])
            .arg(input)
            .arg("-")
            .output()
            .with_context(|| format!("run pdftotext page {page}"))?;
        if !out.status.success() {
            return Err(anyhow!(
                "pdftotext failed on page {page}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let normalized = text.to_lowercase();
        let chars = text.chars().filter(|c| !c.is_whitespace()).count();
        let kind = if chars == 0 {
            "scanned"
        } else if chars < 80 {
            "mixed"
        } else {
            "digital"
        };
        let has_consolidated = [
            "consolidated",
            "konsolidasian",
            "laporan posisi keuangan",
            "statement of financial position",
        ]
        .iter()
        .any(|k| normalized.contains(k));
        let has_notes = [
            "notes to the financial statements",
            "catatan atas laporan keuangan",
            "notes to financial statements",
        ]
        .iter()
        .any(|k| normalized.contains(k));
        let mut languages = Vec::new();
        if ["laporan", "keuangan", "catatan", "konsolidasian"]
            .iter()
            .any(|k| normalized.contains(k))
        {
            languages.push("id".to_string());
        }
        if ["statement", "financial", "notes", "consolidated"]
            .iter()
            .any(|k| normalized.contains(k))
        {
            languages.push("en".to_string());
        }
        all.push(PageClassification {
            page,
            kind: kind.to_string(),
            text_chars: chars,
            has_consolidated,
            has_notes,
            languages,
        });
    }
    let pages_of =
        |f: fn(&PageClassification) -> bool| all.iter().filter(|p| f(p)).map(|p| p.page).collect();
    let summary = Summary {
        digital_pages: all.iter().filter(|p| p.kind == "digital").count() as u32,
        scanned_pages: all.iter().filter(|p| p.kind == "scanned").count() as u32,
        mixed_pages: all.iter().filter(|p| p.kind == "mixed").count() as u32,
        consolidated_statement_pages: pages_of(|p| p.has_consolidated),
        notes_pages: pages_of(|p| p.has_notes),
        id_pages: pages_of(|p| p.languages.iter().any(|x| x == "id")),
        en_pages: pages_of(|p| p.languages.iter().any(|x| x == "en")),
    };
    Ok(PdfInspection {
        input: input.to_path_buf(),
        pages,
        pdfinfo: info_text,
        page_classifications: all,
        summary,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn module_loads() {
        assert!(true);
    }
}
