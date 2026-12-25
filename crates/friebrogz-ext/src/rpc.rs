//! `handle_rpc`: the browser side of the generated shim.
//!
//! Methods: `runtime.getManifest`, `storage.{local,sync,session}.{get,set,remove,clear,
//! getBytesInUse}` (`set`, `remove` and `clear` return the `{key: {oldValue?, newValue?}}`
//! changes object the shim uses for `storage.onChanged`), `tabs.query|create|update`,
//! `declarativeNetRequest.{updateDynamicRules,getDynamicRules,getEnabledRulesets}`,
//! `action.setBadgeText|getBadgeText` and `window.close`. Anything else fails with
//! "Not supported in Friebrogz".

use serde_json::{Value, json};
use url::Url;

use crate::pattern::{UrlSet, strip_fragment};
use crate::storage::Area;
use crate::{Effect, ExtensionManager, RpcContext, RpcResult, TabInfo};
use crate::messaging::Ctx;

pub(crate) const UNSUPPORTED: &str = "Not supported in Friebrogz";

fn tab_json(t: &TabInfo, active: bool, status: &str) -> Value {
    json!({
        "id": t.id,
        "index": 0,
        "windowId": 1,
        "active": active,
        "highlighted": active,
        "pinned": false,
        "incognito": false,
        "url": t.url,
        "title": t.title,
        "status": status,
    })
}

pub(crate) fn string_list(v: Option<&Value>) -> Result<Vec<String>, String> {
    match v {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::String(s)) => Ok(vec![s.clone()]),
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                x.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| "Expected a string".to_string())
            })
            .collect(),
        Some(_) => Err("Expected a string or an array of strings".into()),
    }
}

/// Resolves a tab URL against the extension origin and allows only http(s), `about:blank` and
/// the extension's own pages.
fn resolve_tab_url(ext_id: &str, raw: Option<&str>) -> Result<String, String> {
    let raw = raw.filter(|r| !r.is_empty()).unwrap_or("about:blank");
    let base = Url::parse(&format!("chrome-extension://{ext_id}/")).map_err(|e| e.to_string())?;
    let url = Url::options()
        .base_url(Some(&base))
        .parse(raw)
        .map_err(|e| format!("Invalid URL: {e}"))?;
    let ok = match url.scheme() {
        "http" | "https" => true,
        "about" => url.as_str() == "about:blank",
        "chrome-extension" => url.host_str() == Some(ext_id),
        _ => false,
    };
    if ok {
        Ok(url.into())
    } else {
        Err(format!("Invalid URL scheme: {}", url.scheme()))
    }
}

fn tab_id_param(params: &Value) -> Option<u64> {
    params.get("tabId").and_then(Value::as_u64)
}

impl ExtensionManager {
    pub fn handle_rpc(
        &mut self,
        ext_id: &str,
        ctx: &RpcContext,
        method: &str,
        params: Value,
    ) -> RpcResult {
        let mut effects = Vec::new();
        let value = self.rpc(ext_id, ctx, method, &params, &mut effects);
        if value.is_err() {
            effects.clear();
        }
        RpcResult { value, effects }
    }

    fn rpc(
        &mut self,
        ext_id: &str,
        ctx: &RpcContext,
        method: &str,
        params: &Value,
        effects: &mut Vec<Effect>,
    ) -> Result<Value, String> {
        match self.get(ext_id) {
            None => return Err("unknown extension".into()),
            Some(e) if !e.enabled => return Err("extension is disabled".into()),
            Some(_) => {}
        }
        if !crate::hub::allowed(ctx.caller, method) {
            return Err("Not allowed in content scripts".into());
        }
        if let Some(r) = self.rpc_background(ext_id, ctx, method, params, effects) {
            return r;
        }
        let d = self.data.get_mut(ext_id).ok_or("unknown extension")?;
        let null = Value::Null;
        match method {
            "runtime.getManifest" => Ok(d.localized.clone()),
            "window.close" => {
                effects.push(Effect::ClosePopup);
                Ok(Value::Null)
            }
            "tabs.query" => {
                let Some(tab) = &ctx.active_tab else {
                    return Ok(json!([]));
                };
                if params.get("active").and_then(Value::as_bool) == Some(false) {
                    return Ok(json!([]));
                }
                let urls = string_list(params.get("url"))?;
                if !urls.is_empty() {
                    for u in &urls {
                        crate::pattern::compile_match_pattern(u)
                            .map_err(|e| format!("Invalid url pattern: {e}"))?;
                    }
                    if !UrlSet::from_patterns(&urls).any(strip_fragment(&tab.url)) {
                        return Ok(json!([]));
                    }
                }
                let titles = string_list(params.get("title"))?;
                if !titles.is_empty() && !UrlSet::from_globs(&titles).any(&tab.title) {
                    return Ok(json!([]));
                }
                Ok(json!([tab_json(tab, true, "complete")]))
            }
            "tabs.create" => {
                let url = resolve_tab_url(ext_id, params.get("url").and_then(Value::as_str))?;
                let active = params
                    .get("active")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                effects.push(Effect::OpenTab {
                    url: url.clone(),
                    active,
                });
                // The new tab has no id yet: -1 is Chrome's TAB_ID_NONE.
                let tab = TabInfo {
                    id: u64::MAX,
                    url,
                    title: String::new(),
                };
                let mut v = tab_json(&tab, active, "loading");
                v["id"] = json!(-1);
                Ok(v)
            }
            "tabs.update" => {
                let tab = ctx.active_tab.as_ref().ok_or("No active tab")?;
                if let Some(id) = tab_id_param(params)
                    && id != tab.id
                {
                    return Err(format!("No tab with id: {id}"));
                }
                match params.get("url").and_then(Value::as_str) {
                    Some(raw) => {
                        let url = resolve_tab_url(ext_id, Some(raw))?;
                        effects.push(Effect::UpdateActiveTab { url: url.clone() });
                        let updated = TabInfo {
                            id: tab.id,
                            url,
                            title: tab.title.clone(),
                        };
                        Ok(tab_json(&updated, true, "loading"))
                    }
                    None => Ok(tab_json(tab, true, "complete")),
                }
            }
            "declarativeNetRequest.updateDynamicRules" => {
                let add = match params.get("addRules") {
                    None | Some(Value::Null) => Vec::new(),
                    Some(Value::Array(a)) => a.clone(),
                    Some(_) => return Err("Invalid addRules".into()),
                };
                let remove: Vec<u64> = match params.get("removeRuleIds") {
                    None | Some(Value::Null) => Vec::new(),
                    Some(Value::Array(a)) => a
                        .iter()
                        .map(|x| x.as_u64().ok_or("Invalid removeRuleIds"))
                        .collect::<Result<_, _>>()?,
                    Some(_) => return Err("Invalid removeRuleIds".into()),
                };
                d.dnr.update_dynamic(&add, &remove)?;
                Ok(Value::Null)
            }
            "declarativeNetRequest.getDynamicRules" => {
                Ok(Value::Array(d.dnr.dynamic_rules().to_vec()))
            }
            "declarativeNetRequest.getEnabledRulesets" => Ok(json!(d.dnr.enabled_rulesets)),
            "action.setBadgeText" => {
                let text = match params.get("text") {
                    None | Some(Value::Null) => String::new(),
                    Some(Value::String(s)) => s.clone(),
                    Some(_) => return Err("Invalid text".into()),
                };
                let key = tab_id_param(params);
                if text.is_empty() {
                    d.badge.remove(&key);
                } else {
                    d.badge.insert(key, text);
                }
                Ok(Value::Null)
            }
            "action.getBadgeText" => {
                let text = tab_id_param(params)
                    .and_then(|t| d.badge.get(&Some(t)))
                    .or_else(|| d.badge.get(&None))
                    .cloned()
                    .unwrap_or_default();
                Ok(Value::String(text))
            }
            m => {
                let mut parts = m.splitn(3, '.');
                let (Some("storage"), Some(area), Some(op)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    return Err(UNSUPPORTED.into());
                };
                let area = match area {
                    "local" | "sync" => Area::Local,
                    "session" => Area::Session,
                    _ => return Err(UNSUPPORTED.into()),
                };
                let arg = if params.is_null() { &null } else { params };
                let st = &mut d.storage;
                let res = match op {
                    "get" => st.get(area, arg),
                    "set" => st.set(area, arg),
                    "remove" => st.remove(area, arg),
                    "clear" => Ok(st.clear(area)),
                    "getBytesInUse" => st.bytes_in_use(area, arg).map(|n| json!(n)),
                    _ => Err(UNSUPPORTED.into()),
                };
                if matches!(op, "set" | "remove" | "clear")
                    && let Ok(changes) = &res
                    && changes.as_object().is_some_and(|o| !o.is_empty())
                {
                    // Other contexts of the extension hear about it; the caller fires its own.
                    let origin = crate::hub::caller_ctx(ctx).ok().map(|(c, _)| c);
                    let area_name = m.split('.').nth(1).unwrap_or("local");
                    let targets = d.bg.hub.broadcast(
                        "storage.onChanged",
                        json!([changes, area_name]),
                        origin.as_ref(),
                    );
                    if targets.contains(&Ctx::Background) {
                        d.bg.life.wake(std::time::Instant::now());
                    }
                }
                res
            }
        }
    }
}
