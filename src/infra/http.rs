use anyhow::{Result, bail};
use futures_util::StreamExt;
use reqwest::Client;
use std::path::{Component, Path};
use std::time::Duration;

pub fn build_client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent(format!("dank-tool/{}", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(30))
        .build()?)
}

/// Returns `true` only for HTTPS URLs.
pub fn is_https_url(url: &str) -> bool {
    url.len() >= 8 && url[..8].eq_ignore_ascii_case("https://")
}

/// Returns `true` only when `name` is a single safe filename component with no path traversal
/// or Windows drive/separator characters.
pub fn is_safe_asset_name(name: &str) -> bool {
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains(':')
        || name.contains('\0')
        || name == "."
        || name == ".."
    {
        return false;
    }
    let mut comps = Path::new(name).components();
    matches!(comps.next(), Some(Component::Normal(_))) && comps.next().is_none()
}

/// Downloads a URL response body while enforcing a hard byte ceiling so hostile or
/// unexpectedly large payloads cannot exhaust memory.
pub async fn fetch_bytes_limited(
    client: &Client,
    url: &str,
    max_bytes: usize,
    require_https: bool,
) -> Result<Vec<u8>> {
    if require_https && !is_https_url(url) {
        bail!("refusing non-HTTPS URL: {url}");
    }
    let resp = client.get(url).send().await?.error_for_status()?;
    if require_https && resp.url().scheme() != "https" {
        bail!("redirected to non-HTTPS URL: {}", resp.url());
    }
    if let Some(len) = resp.content_length()
        && len > max_bytes as u64
    {
        bail!("response exceeds size limit ({len} > {max_bytes} bytes): {url}");
    }
    let mut stream = resp.bytes_stream();
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if out.len().saturating_add(chunk.len()) > max_bytes {
            bail!("response stream exceeded size limit ({max_bytes} bytes): {url}");
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_and_safe_asset_name_checks() {
        assert!(is_https_url("https://github.com/SirDank/dank.tool"));
        assert!(is_https_url("HTTPS://example.com/file"));
        assert!(!is_https_url("http://example.com/file"));
        assert!(!is_https_url("file:///etc/passwd"));

        assert!(is_safe_asset_name("dank-tool-setup-4.0.0.exe"));
        assert!(!is_safe_asset_name(""));
        assert!(!is_safe_asset_name(".."));
        assert!(!is_safe_asset_name("../evil.exe"));
        assert!(!is_safe_asset_name("dir/file.exe"));
        assert!(!is_safe_asset_name("dir\\file.exe"));
        assert!(!is_safe_asset_name("C:evil.exe"));
    }
}
