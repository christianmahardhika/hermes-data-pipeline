//! Bounded HTTP retrieval for official filing PDFs.

use anyhow::{bail, Context, Result};
use reqwest::{redirect::Policy, Client, StatusCode};
use std::time::Duration;

const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
const OFFICIAL_HOST: &str = "www.smart-tbk.com";

/// Download a filing PDF from the official SMART website.
///
/// The URL is deliberately restricted to HTTPS on the exact official host;
/// redirects are disabled so the trust boundary cannot be widened implicitly.
pub async fn fetch(url: &str) -> Result<Vec<u8>> {
    let parsed = reqwest::Url::parse(url).context("invalid filing URL")?;
    if parsed.scheme() != "https"
        || parsed.host_str() != Some(OFFICIAL_HOST)
        || parsed.port().is_some()
        || parsed.username() != ""
        || parsed.password().is_some()
    {
        bail!("filing URL must use HTTPS on {OFFICIAL_HOST} without credentials or a custom port");
    }

    let client = Client::builder()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .user_agent("hermes-data-pipeline/filing-fetch")
        .build()
        .context("build filing HTTP client")?;

    let response = client.get(parsed).send().await.context("fetch filing")?;
    decode(response).await
}

async fn decode(response: reqwest::Response) -> Result<Vec<u8>> {
    if response.status() == StatusCode::FORBIDDEN {
        bail!("official filing server returned HTTP 403");
    }
    if response.status().is_redirection() {
        bail!("filing redirects are not permitted");
    }
    if !response.status().is_success() {
        bail!("official filing server returned HTTP {}", response.status());
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_BODY_BYTES as u64)
    {
        bail!("filing response exceeds the 16 MiB limit");
    }
    if response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().contains("text/html"))
    {
        bail!("filing response has an HTML content type");
    }

    let mut body = Vec::new();
    let mut stream = response;
    while let Some(chunk) = stream.chunk().await.context("read filing response")? {
        if body.len().saturating_add(chunk.len()) > MAX_BODY_BYTES {
            bail!("filing response exceeds the 16 MiB limit");
        }
        body.extend_from_slice(&chunk);
    }
    if body.len() < 5 || &body[..5] != b"%PDF-" {
        bail!("filing response is not a PDF");
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn rejects_http_errors_and_invalid_content() {
        for (code, expected) in [
            (403, "403"),
            (302, "redirect"),
            (500, "500"),
            (200, "not a PDF"),
        ] {
            let r = Client::builder()
                .no_proxy()
                .redirect(Policy::none())
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap();
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                use std::io::{Read, Write};
                let (mut s, _) = listener.accept().unwrap();
                s.read(&mut [0; 4096]).unwrap();
                write!(
                    s,
                    "HTTP/1.1 {code} Test\r\nContent-Length: 3\r\nConnection: close\r\n\r\nbad"
                )
                .unwrap();
            });
            let resp = r.get(format!("http://{addr}/")).send().await.unwrap();
            assert!(decode(resp)
                .await
                .unwrap_err()
                .to_string()
                .contains(expected));
            server.join().unwrap();
        }
        assert!(fetch("https://example.org/").await.is_err());
    }
}
