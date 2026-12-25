use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::cache::{self, LISTS_DIR, RESOURCES_FILE, UPDATED_FILE};
use crate::{Blocker, RESOURCES_URL};

pub trait Fetch {
    fn get(&self, url: &str) -> Result<String, String>;
}

/// HTTPS fetcher on ureq. Needs a process-wide rustls `CryptoProvider` installed by the app.
pub struct HttpFetch;

const MAX_BODY_BYTES: u64 = 64 * 1024 * 1024;

impl Fetch for HttpFetch {
    fn get(&self, url: &str) -> Result<String, String> {
        // Lists decide what the browser blocks and hides, so a plain-HTTP list could be replaced
        // on the way. Only the requested URL is checked here; a redirect from https to http is
        // not (ureq's `https_only` option would cover it).
        if !url.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://")) {
            return Err(format!("refusing to download a filter list over a non-HTTPS URL: {url}"));
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(90)))
            .build()
            .into();
        let mut response = agent.get(url).call().map_err(|e| e.to_string())?;
        response
            .body_mut()
            .with_config()
            .limit(MAX_BODY_BYTES)
            .read_to_string()
            .map_err(|e| e.to_string())
    }
}

/// Time since the last successful `update`, if the cache has one.
pub fn cache_age(dir: &Path) -> Option<Duration> {
    let secs: u64 = fs::read_to_string(dir.join(UPDATED_FILE))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(Duration::from_secs(now.saturating_sub(secs)))
}

/// Fetches every list and the resources, rebuilds the engine and saves the cache.
///
/// A list that fails to download falls back to its saved raw copy in `dir/lists/<id>.txt` and is
/// skipped when there is none. Failed resources fall back to the previous `resources.json`.
/// Errors only when no list text is available at all.
pub fn update(
    dir: &Path,
    list_urls: &[(String, String)],
    fetch: &dyn Fetch,
) -> Result<Blocker, String> {
    let lists_dir = dir.join(LISTS_DIR);
    fs::create_dir_all(&lists_dir).map_err(|e| format!("create {}: {e}", lists_dir.display()))?;

    let mut lists = Vec::with_capacity(list_urls.len());
    for (id, url) in list_urls {
        let path = lists_dir.join(cache::list_file_name(id));
        match fetch.get(url) {
            Ok(text) if !text.trim().is_empty() => {
                if let Err(e) = cache::write_atomic(&path, text.as_bytes()) {
                    log::warn!("could not save filter list {id}: {e}");
                }
                lists.push((id.clone(), text));
            }
            outcome => {
                let reason = match outcome {
                    Err(e) => e,
                    Ok(_) => "empty response".to_owned(),
                };
                match fs::read_to_string(&path) {
                    Ok(saved) if !saved.trim().is_empty() => {
                        log::warn!("filter list {id} failed ({reason}); using saved copy");
                        lists.push((id.clone(), saved));
                    }
                    _ => log::warn!("filter list {id} failed ({reason}); skipped"),
                }
            }
        }
    }
    if lists.is_empty() {
        return Err("no filter list could be downloaded or loaded from cache".to_owned());
    }

    let resources_path = dir.join(RESOURCES_FILE);
    let resources = match fetch.get(RESOURCES_URL) {
        Ok(json) if serde_json::from_str::<serde_json::Value>(&json).is_ok() => {
            if let Err(e) = cache::write_atomic(&resources_path, json.as_bytes()) {
                log::warn!("could not save resources: {e}");
            }
            Some(json)
        }
        outcome => {
            let reason = outcome.err().unwrap_or_else(|| "invalid JSON".to_owned());
            log::warn!("resources failed ({reason}); using previous copy");
            fs::read_to_string(&resources_path).ok()
        }
    };

    let blocker = Blocker::build(&lists, resources.as_deref());
    blocker
        .save_cache(dir)
        .map_err(|e| format!("save cache: {e}"))?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    cache::write_atomic(&dir.join(UPDATED_FILE), now.to_string().as_bytes())
        .map_err(|e| format!("save timestamp: {e}"))?;
    Ok(blocker)
}
