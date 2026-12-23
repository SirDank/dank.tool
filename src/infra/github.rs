use anyhow::Result;
use chrono::Utc;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::config::atomic_write_json;

const CACHE_TTL_SECS: i64 = 3600;
const MAX_GITHUB_JSON_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedEntry {
    pub value: String,
    pub fetched_at: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct CacheFile {
    entries: BTreeMap<String, CachedEntry>,
}

fn cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join("github_cache.json")
}

fn load_cache(data_dir: &Path) -> CacheFile {
    fs::read(cache_path(data_dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn is_fresh(entry: &CachedEntry, now: i64) -> bool {
    now - entry.fetched_at < CACHE_TTL_SECS
}

/// Fetches the latest commit date + short SHA (`"YYYY-MM-DD (abc1234)"`) for `repo`
/// with 1h TTL disk caching. Falls back to stale cache entries when offline or rate-limited.
pub async fn latest_commit_date(
    client: &Client,
    data_dir: &Path,
    repo: &str,
) -> Result<Option<String>> {
    let now = Utc::now().timestamp();
    let dir_read = data_dir.to_path_buf();
    let mut cache = tokio::task::spawn_blocking(move || load_cache(&dir_read))
        .await
        .unwrap_or_default();
    let key = format!("commit_v2:{repo}");

    if let Some(entry) = cache.entries.get(&key)
        && is_fresh(entry, now)
    {
        return Ok(Some(entry.value.clone()));
    }

    let url = format!("https://api.github.com/repos/{repo}/commits?per_page=1");
    if let Ok(bytes) =
        crate::infra::http::fetch_bytes_limited(client, &url, MAX_GITHUB_JSON_BYTES, true).await
        && let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes)
        && let Some(date) = json[0]["commit"]["author"]["date"].as_str()
    {
        let day: String = date.chars().take(10).collect();
        let sha: String = json[0]["sha"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(7)
            .collect();
        let value = if sha.is_empty() {
            day
        } else {
            format!("{day}  ({sha})")
        };
        cache.entries.insert(
            key,
            CachedEntry {
                value: value.clone(),
                fetched_at: now,
            },
        );
        let path = cache_path(data_dir);
        let _ = tokio::task::spawn_blocking(move || atomic_write_json(&path, &cache)).await;
        return Ok(Some(value));
    }

    Ok(cache.entries.get(&key).map(|e| e.value.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ttl_checks_one_hour_window() {
        let now = 10_000;
        let fresh = CachedEntry {
            value: "2026-12-22T00:00:00Z".into(),
            fetched_at: now - 3599,
        };
        let stale = CachedEntry {
            value: "2026-12-22T00:00:00Z".into(),
            fetched_at: now - 3600,
        };
        assert!(is_fresh(&fresh, now));
        assert!(!is_fresh(&stale, now));
    }
}
