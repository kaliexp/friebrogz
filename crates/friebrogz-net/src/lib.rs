//! Friebrogz network gate (see CONTRACT-APP.md): the `load_web_resource` hook (RPC bridge,
//! extension DNR, adblock), per-tab content injection, `chrome-extension://`, filter list updates
//! and the data the extension UI shows.

mod classify;
mod datauri;
mod icons;
mod lists;
mod protocol;
mod ratelimit;
mod rpc;
mod update;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use friebrogz_blocker::{Blocker, DEFAULT_LISTS, Verdict, cache_age, generic_hide_script};
use friebrogz_core::paths::Paths;
use friebrogz_core::settings::{AdblockSettings, Language, Settings};
use friebrogz_ext::{Effect, ExtensionManager, NetAction, NetRequest, RpcContext, TabInfo};
use friebrogz_ui::{AdblockView, ExtensionView, FilterListView};
use http::header::{ACCESS_CONTROL_ALLOW_ORIGIN, CACHE_CONTROL, CONTENT_TYPE, LOCATION};
use http::{HeaderMap, HeaderValue, StatusCode};
use serde_json::{Value, json};
use servo::protocol_handler::ProtocolRegistry;
use servo::user_contents::{UserScript, UserStyleSheet};
use servo::{Servo, UserContentManager, WebResourceLoad, WebResourceRequest, WebResourceResponse};
use url::Url;

use classify::{request_kind, resource_type};
use icons::IconCache;
use lists::{enabled_lists, host_excepted, list_enabled};
use protocol::ExtensionProtocol;
use ratelimit::RateLimiter;
use rpc::{Principal, RPC_BASE, RPC_HOST, Tokens, dispatch, is_internal};
use update::Updater;

const COSMETIC_CSS_URL: &str = "https://friebrogz.internal/cosmetic.css";
const RPC_LIMIT_PER_SECOND: u32 = 200;
/// Longest class/id list the generic-hide RPC accepts per call.
const MAX_HIDE_VALUES: usize = 2000;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabCtx {
    pub id: u64,
    pub url: String,
    pub title: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoadCtx {
    pub tab: Option<TabCtx>,
    pub active_tab: Option<TabCtx>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetEffect {
    OpenTab { url: Url, active: bool },
    UpdateActiveTab { url: Url },
    ClosePopup,
    RefreshUi,
}

/// What `handle_load` does with a request.
enum Decision {
    Pass,
    Cancel,
    Redirect(Url),
    Data(String, Vec<u8>),
    Internal(u16, Vec<u8>),
}

struct Config {
    adblock: AdblockSettings,
    lang: Language,
}

struct TabContent {
    ucm: Rc<UserContentManager>,
    scripts: Vec<Rc<UserScript>>,
    sheets: Vec<Rc<UserStyleSheet>>,
    /// Hash of the installed set; an identical set is left alone.
    signature: Option<u64>,
}

pub struct Net {
    ext: Arc<Mutex<ExtensionManager>>,
    blocker: RefCell<Arc<Blocker>>,
    /// The cached engine is held in memory (it is dropped while adblock is off).
    resident: Cell<bool>,
    config: RefCell<Config>,
    tokens: RefCell<Tokens>,
    limiter: RefCell<RateLimiter>,
    tabs: RefCell<HashMap<u64, TabContent>>,
    blocked: RefCell<HashMap<u64, u32>>,
    updater: Updater,
    icons: RefCell<IconCache>,
}

fn lang_code(lang: Language) -> &'static str {
    if lang == Language::Ru { "ru" } else { "en" }
}

fn adblock_allows(adb: &AdblockSettings, url: &Url) -> bool {
    adb.enabled
        && (adb.site_exceptions.is_empty()
            || url
                .host_str()
                .is_none_or(|h| !host_excepted(h, &adb.site_exceptions)))
}

fn tab_info(t: &TabCtx) -> TabInfo {
    TabInfo {
        id: t.id,
        url: t.url.clone(),
        title: t.title.clone(),
    }
}

fn str_list(params: &Value, key: &str) -> Vec<String> {
    params
        .get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .take(MAX_HIDE_VALUES)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn rpc_headers() -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    h.insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h
}

fn respond(load: WebResourceLoad, status: StatusCode, headers: HeaderMap, body: Vec<u8>) {
    let url = load.request.url.as_url().clone();
    let mut intercepted = load.intercept(
        WebResourceResponse::new(url)
            .headers(headers)
            .status_code(status),
    );
    if !body.is_empty() {
        intercepted.send_body_data(body);
    }
    intercepted.finish();
}

fn cancel(load: WebResourceLoad) {
    let url = load.request.url.as_url().clone();
    load.intercept(WebResourceResponse::new(url)).cancel();
}

impl Net {
    /// Loads the blocker cache (an empty blocker when there is none, or while adblock is off) and
    /// the extension manager. Starts a filter update on a worker thread when the cache is
    /// missing or older than the update interval.
    pub fn new(paths: &Paths, settings: &Settings, wake: Box<dyn Fn() + Send + Sync>) -> Net {
        let blocker_dir = paths.blocker_dir();
        let lang = settings.resolved_language();
        let adb = &settings.adblock;
        let age = cache_age(&blocker_dir);
        let blocker = if adb.enabled {
            Blocker::load_cache(&blocker_dir)
        } else {
            None
        }
        .unwrap_or_else(Blocker::empty);

        let mut ext = ExtensionManager::load(&paths.extensions_dir(), &paths.extension_storage_dir());
        ext.set_ui_language(lang_code(lang));

        let updater = Updater::new(blocker_dir, Arc::from(wake), age);
        if adb.enabled {
            let stale = age.is_none_or(|a| {
                adb.update_interval_hours > 0
                    && a > Duration::from_secs(adb.update_interval_hours.saturating_mul(3600))
            });
            if stale {
                updater.start_update(enabled_lists(adb, lang));
            }
        }

        Net {
            ext: Arc::new(Mutex::new(ext)),
            blocker: RefCell::new(Arc::new(blocker)),
            resident: Cell::new(adb.enabled),
            config: RefCell::new(Config {
                adblock: adb.clone(),
                lang,
            }),
            tokens: RefCell::new(Tokens::new()),
            limiter: RefCell::new(RateLimiter::new(RPC_LIMIT_PER_SECOND, Duration::from_secs(1))),
            tabs: RefCell::new(HashMap::new()),
            blocked: RefCell::new(HashMap::new()),
            updater,
            icons: RefCell::new(IconCache::default()),
        }
    }

    /// Registers `chrome-extension` (secure, fetchable) backed by the extension manager.
    pub fn protocol_registry(&self) -> ProtocolRegistry {
        let mut registry = ProtocolRegistry::default();
        let handler = ExtensionProtocol::new(Arc::clone(&self.ext));
        if let Err(e) = registry.register("chrome-extension", handler) {
            log::error!("cannot register chrome-extension://: {e:?}");
        }
        registry
    }

    /// The tab's content manager, created on first use and kept until `release_tab`.
    pub fn tab_content(&self, servo: &Servo, tab: u64) -> Rc<UserContentManager> {
        let mut tabs = self.tabs.borrow_mut();
        let content = tabs.entry(tab).or_insert_with(|| TabContent {
            ucm: Rc::new(UserContentManager::new(servo)),
            scripts: Vec::new(),
            sheets: Vec::new(),
            signature: None,
        });
        Rc::clone(&content.ucm)
    }

    /// A content manager that defines `chrome`/`browser` for the extension's popup page.
    pub fn popup_content(&self, servo: &Servo, ext_id: &str) -> Rc<UserContentManager> {
        let ucm = Rc::new(UserContentManager::new(servo));
        let token = self.tokens.borrow_mut().token_for(ext_id);
        let js = lock(&self.ext).page_shim(ext_id, RPC_BASE, &token);
        if !js.is_empty() {
            ucm.add_script(Rc::new(UserScript::new(js, None)));
        }
        ucm
    }

    pub fn release_tab(&self, tab: u64) {
        self.tabs.borrow_mut().remove(&tab);
        self.blocked.borrow_mut().remove(&tab);
    }

    /// `WebViewDelegate::load_web_resource`. Answers `https://friebrogz.internal/*`, applies
    /// extension DNR then the blocker (never to main-frame documents; respects the global toggle
    /// and site exceptions), counts blocked requests per tab and, on a main-frame http(s) load,
    /// recomputes the tab's user content. Drops `load` untouched when nothing applies.
    pub fn handle_load(&self, ctx: &LoadCtx, load: WebResourceLoad) -> Vec<NetEffect> {
        self.process(ctx, load, true)
    }

    /// `ServoDelegate::load_web_resource` (workers): bridge, DNR and blocker only.
    pub fn handle_detached_load(&self, load: WebResourceLoad) {
        self.process(&LoadCtx::default(), load, false);
    }

    fn process(&self, ctx: &LoadCtx, load: WebResourceLoad, tab_scoped: bool) -> Vec<NetEffect> {
        let mut effects = Vec::new();
        let decision = {
            let req = &load.request;
            let url = req.url.as_url();
            if is_internal(url) {
                let sender = req.referrer_url.as_ref().map_or("", |u| u.as_str());
                let (status, body) = self.answer_internal(url, ctx, sender, &mut effects);
                Decision::Internal(status, body)
            } else {
                if tab_scoped
                    && req.is_for_main_frame
                    && !req.is_redirect
                    && let Some(tab) = &ctx.tab
                {
                    self.blocked.borrow_mut().remove(&tab.id);
                }
                self.decide(ctx, req)
            }
        };
        match decision {
            Decision::Internal(status, body) => {
                let headers = if status == 404 { HeaderMap::new() } else { rpc_headers() };
                let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                respond(load, status, headers, body);
            },
            Decision::Cancel => {
                self.count_blocked(ctx);
                cancel(load);
            },
            Decision::Redirect(target) => match HeaderValue::from_str(target.as_str()) {
                Ok(location) => {
                    let mut headers = HeaderMap::new();
                    headers.insert(LOCATION, location);
                    respond(load, StatusCode::FOUND, headers, Vec::new());
                },
                Err(_) => cancel(load),
            },
            Decision::Data(mime, body) => {
                self.count_blocked(ctx);
                let mut headers = HeaderMap::new();
                if let Ok(mime) = HeaderValue::from_str(&mime) {
                    headers.insert(CONTENT_TYPE, mime);
                }
                headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
                respond(load, StatusCode::OK, headers, body);
            },
            Decision::Pass => {
                if tab_scoped {
                    let req = &load.request;
                    let url = req.url.as_url();
                    if req.is_for_main_frame
                        && !req.is_redirect
                        && matches!(url.scheme(), "http" | "https")
                        && let Some(tab) = &ctx.tab
                    {
                        self.rebuild_content(tab.id, url);
                    }
                }
                drop(load);
            },
        }
        effects
    }

    fn count_blocked(&self, ctx: &LoadCtx) {
        if let Some(tab) = &ctx.tab {
            let mut blocked = self.blocked.borrow_mut();
            let n = blocked.entry(tab.id).or_insert(0);
            *n = n.saturating_add(1);
        }
    }

    /// Extension DNR, then the blocker.
    fn decide(&self, ctx: &LoadCtx, req: &WebResourceRequest) -> Decision {
        let url = req.url.as_url();
        let tab_url: Option<Url> = if req.referrer_url.is_none() {
            ctx.tab.as_ref().and_then(|t| Url::parse(&t.url).ok())
        } else {
            None
        };
        let initiator: Option<&Url> = req
            .referrer_url
            .as_ref()
            .map(|u| u.as_url())
            .or(tab_url.as_ref());
        let destination = req.destination;

        let action = lock(&self.ext).check_request(&NetRequest {
            url,
            initiator,
            kind: resource_type(destination),
            method: req.method.as_str(),
        });
        match action {
            NetAction::Block => return Decision::Cancel,
            NetAction::Redirect(target) | NetAction::Upgrade(target) => {
                return Decision::Redirect(target);
            },
            NetAction::None => {},
        }

        let is_document = req.is_for_main_frame || destination == content_security_policy::Destination::Document;
        if is_document || !self.site_blocking(ctx, initiator) {
            return Decision::Pass;
        }
        let verdict = {
            let blocker = self.blocker.borrow();
            blocker.check(
                url.as_str(),
                initiator.map_or("", Url::as_str),
                request_kind(destination),
            )
        };
        match verdict {
            Verdict::Allow => Decision::Pass,
            Verdict::Block => Decision::Cancel,
            Verdict::Redirect(data_url) => match datauri::decode(&data_url) {
                Some((mime, body)) => Decision::Data(mime, body),
                None => Decision::Pass,
            },
        }
    }

    /// Blocking applies to the page the request belongs to: the tab's URL, else the initiator.
    fn site_blocking(&self, ctx: &LoadCtx, initiator: Option<&Url>) -> bool {
        let config = self.config.borrow();
        let adb = &config.adblock;
        if !adb.enabled {
            return false;
        }
        if adb.site_exceptions.is_empty() {
            return true;
        }
        match &ctx.tab {
            Some(tab) => match Url::parse(&tab.url) {
                Ok(url) => adblock_allows(adb, &url),
                Err(_) => initiator.is_none_or(|u| adblock_allows(adb, u)),
            },
            None => initiator.is_none_or(|u| adblock_allows(adb, u)),
        }
    }

    fn answer_internal(
        &self,
        url: &Url,
        ctx: &LoadCtx,
        sender: &str,
        effects: &mut Vec<NetEffect>,
    ) -> (u16, Vec<u8>) {
        let tokens = self.tokens.borrow();
        let mut limiter = self.limiter.borrow_mut();
        let mut handler = |principal: &Principal, method: &str, params: Value| {
            self.rpc_call(principal, method, params, ctx, sender, effects)
        };
        dispatch(url, &tokens, &mut limiter, Instant::now(), &mut handler)
    }

    fn rpc_call(
        &self,
        principal: &Principal,
        method: &str,
        params: Value,
        ctx: &LoadCtx,
        sender: &str,
        effects: &mut Vec<NetEffect>,
    ) -> Result<Value, String> {
        match principal {
            Principal::Internal => match method {
                "blocker.hide" => {
                    let blocker = Arc::clone(&self.blocker.borrow());
                    let css = blocker.generic_hide_css(
                        &str_list(&params, "classes"),
                        &str_list(&params, "ids"),
                        &str_list(&params, "exceptions"),
                    );
                    Ok(json!({ "css": css }))
                },
                _ => Err(format!("unknown method: {method}")),
            },
            Principal::Extension(id) => {
                let rpc_ctx = RpcContext {
                    tab: ctx.tab.as_ref().map(tab_info),
                    active_tab: ctx.active_tab.as_ref().map(tab_info),
                    sender_url: sender.to_owned(),
                };
                let result = lock(&self.ext).handle_rpc(id, &rpc_ctx, method, params);
                for effect in result.effects {
                    match effect {
                        Effect::OpenTab { url, active } => {
                            if let Ok(url) = Url::parse(&url) {
                                effects.push(NetEffect::OpenTab { url, active });
                            }
                        },
                        Effect::UpdateActiveTab { url } => {
                            if let Ok(url) = Url::parse(&url) {
                                effects.push(NetEffect::UpdateActiveTab { url });
                            }
                        },
                        Effect::ClosePopup => effects.push(NetEffect::ClosePopup),
                    }
                }
                if method == "action.setBadgeText" && result.value.is_ok() {
                    effects.push(NetEffect::RefreshUi);
                }
                result.value
            },
        }
    }

    /// Replaces the tab's user content with the set for `url`: blocker cosmetics and scriptlets,
    /// the generic-hide script and extension content scripts and styles. The new set applies to
    /// the next document, which is the one being fetched.
    fn rebuild_content(&self, tab: u64, url: &Url) {
        if !self.tabs.borrow().contains_key(&tab) {
            return;
        }
        let (site_on, cosmetic) = {
            let config = self.config.borrow();
            (adblock_allows(&config.adblock, url), config.adblock.cosmetic)
        };

        let mut scripts: Vec<String> = Vec::new();
        let mut sheets: Vec<(String, Url)> = Vec::new();
        if site_on {
            let blocker = Arc::clone(&self.blocker.borrow());
            let cosmetics = blocker.cosmetics(url.as_str());
            if cosmetic
                && !cosmetics.hide_css.is_empty()
                && let Ok(css_url) = Url::parse(COSMETIC_CSS_URL)
            {
                sheets.push((cosmetics.hide_css, css_url));
            }
            if !cosmetics.scriptlets.is_empty() {
                scripts.push(cosmetics.scriptlets);
            }
            if cosmetic && !cosmetics.generichide {
                let tokens = self.tokens.borrow();
                scripts.push(generic_hide_script(RPC_BASE, tokens.internal(), &cosmetics.exceptions));
            }
        }
        let injections =
            lock(&self.ext).content_injections(url, RPC_BASE, &|id| self.tokens.borrow_mut().token_for(id));
        for injection in injections {
            if !injection.js.is_empty() {
                scripts.push(injection.js);
            }
            if !injection.css.trim().is_empty()
                && let Ok(css_url) = Url::parse(&format!("https://{RPC_HOST}/ext/{}.css", injection.ext_id))
            {
                sheets.push((injection.css, css_url));
            }
        }

        let mut hasher = DefaultHasher::new();
        scripts.hash(&mut hasher);
        for (css, css_url) in &sheets {
            css.hash(&mut hasher);
            css_url.as_str().hash(&mut hasher);
        }
        let signature = hasher.finish();

        let mut tabs = self.tabs.borrow_mut();
        let Some(content) = tabs.get_mut(&tab) else {
            return;
        };
        if content.signature == Some(signature) {
            return;
        }
        for old in content.scripts.drain(..) {
            content.ucm.remove_script(old);
        }
        for old in content.sheets.drain(..) {
            content.ucm.remove_stylesheet(old);
        }
        for js in scripts {
            let script = Rc::new(UserScript::new(js, None));
            content.ucm.add_script(Rc::clone(&script));
            content.scripts.push(script);
        }
        for (css, css_url) in sheets {
            let sheet = Rc::new(UserStyleSheet::new(css, css_url));
            content.ucm.add_stylesheet(Rc::clone(&sheet));
            content.sheets.push(sheet);
        }
        content.signature = Some(signature);
    }

    /// Swaps in a finished filter update; true when the UI should refresh.
    pub fn poll(&self) -> bool {
        let (changed, engine) = self.updater.poll();
        if let Some(engine) = engine
            && self.config.borrow().adblock.enabled
        {
            *self.blocker.borrow_mut() = Arc::new(engine);
        }
        changed
    }

    pub fn blocked_count(&self, tab: u64) -> u32 {
        self.blocked.borrow().get(&tab).copied().unwrap_or(0)
    }

    /// The global toggle is on and the page's host is not a site exception.
    pub fn adblock_on(&self, page_url: &str) -> bool {
        let config = self.config.borrow();
        match Url::parse(page_url) {
            Ok(url) => adblock_allows(&config.adblock, &url),
            Err(_) => config.adblock.enabled,
        }
    }

    /// Applies toggles, lists, exceptions and the UI language. Starts an update when the
    /// enabled lists changed and loads the cached engine when adblock was switched on.
    pub fn apply_settings(&self, settings: &Settings) {
        let lang = settings.resolved_language();
        let adb = &settings.adblock;
        let lists = enabled_lists(adb, lang);
        let (lists_changed, lang_changed) = {
            let mut config = self.config.borrow_mut();
            let changed = (enabled_lists(&config.adblock, config.lang) != lists, config.lang != lang);
            config.adblock = adb.clone();
            config.lang = lang;
            changed
        };
        if lang_changed {
            lock(&self.ext).set_ui_language(lang_code(lang));
        }
        if adb.enabled {
            if !self.resident.replace(true) {
                self.updater.start_load();
            }
            if lists_changed {
                self.updater.start_update(lists);
            }
        } else if self.resident.replace(false) {
            *self.blocker.borrow_mut() = Arc::new(Blocker::empty());
        }
    }

    /// Fetches the lists enabled in `settings` now.
    pub fn update_filter_lists(&self, settings: &Settings) {
        self.updater
            .start_update(enabled_lists(&settings.adblock, settings.resolved_language()));
    }

    pub fn adblock_view(&self) -> AdblockView {
        let status = self.updater.status();
        AdblockView {
            rule_count: self.blocker.borrow().rule_count(),
            updating: status.updating,
            last_update_secs: status.age.map(|a| a.as_secs()),
            last_error: status.last_error,
        }
    }

    pub fn filter_lists(&self) -> Vec<FilterListView> {
        let config = self.config.borrow();
        DEFAULT_LISTS
            .iter()
            .map(|l| FilterListView {
                id: l.id.to_owned(),
                name: l.name.to_owned(),
                default_enabled: list_enabled(&config.adblock, l.id, l.default_enabled, config.lang),
            })
            .collect()
    }

    pub fn extensions_view(&self, ctx: &egui::Context, active_tab: Option<u64>) -> Vec<ExtensionView> {
        let ext = lock(&self.ext);
        let mut icons = self.icons.borrow_mut();
        ext.list()
            .iter()
            .map(|e| ExtensionView {
                id: e.id.clone(),
                name: e.name.clone(),
                version: e.version.clone(),
                description: e.description.clone(),
                icon: icons.get(ctx, &e.id, e.icon.as_deref()),
                enabled: e.enabled,
                has_popup: e.popup.is_some(),
                badge: ext.badge_text(&e.id, active_tab),
            })
            .collect()
    }

    pub fn popup_url(&self, ext_id: &str) -> Option<Url> {
        let ext = lock(&self.ext);
        let e = ext.get(ext_id).filter(|e| e.enabled)?;
        let popup = e.popup.as_deref()?;
        Url::parse(&format!("chrome-extension://{}/{}", e.id, popup.trim_start_matches('/'))).ok()
    }

    pub fn install_file(&self, path: &Path) -> Result<String, String> {
        lock(&self.ext).install_file(path).map_err(|e| e.to_string())
    }

    pub fn install_unpacked(&self, dir: &Path) -> Result<String, String> {
        lock(&self.ext).install_unpacked(dir).map_err(|e| e.to_string())
    }

    pub fn set_extension_enabled(&self, id: &str, enabled: bool) -> Result<(), String> {
        lock(&self.ext).set_enabled(id, enabled).map_err(|e| e.to_string())
    }

    pub fn remove_extension(&self, id: &str) -> Result<(), String> {
        lock(&self.ext).uninstall(id).map_err(|e| e.to_string())?;
        self.icons.borrow_mut().forget(id);
        Ok(())
    }

    /// Writes extension storage to disk (call on a timer and at exit).
    pub fn flush(&self) {
        if let Err(e) = lock(&self.ext).flush() {
            log::warn!("flushing extension storage: {e}");
        }
    }
}
