//! Friebrogz WebExtensions subset: packages, manifests, content scripts, declarativeNetRequest,
//! storage and the `chrome`/`browser` API shim that talks to the browser over RPC.
//!
//! Package signatures (CRX2/CRX3) are not verified in v1: installing a package is an explicit
//! user action, and the CRX header is only used to learn the extension ID.

pub mod alarms;
pub mod background;
mod content;
pub mod dnr;
mod hub;
pub mod i18n;
mod js;
pub mod lifecycle;
pub mod manifest;
pub mod messaging;
pub mod package;
pub mod pattern;
mod rpc;
pub mod storage;
pub mod tabinfo;
mod util;

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use content::{ContentScript, WebAccessible};
use dnr::{Ctx, Decision, ExtDnr};
pub use dnr::{NetAction, NetRequest};
use i18n::Messages;
use storage::Storage;
pub use hub::{BgCommand, EXEC_URL_PLACEHOLDER, caller_ctx, unix_ms};
pub use tabinfo::TabEntry;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extension {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub manifest_version: u8,
    pub dir: PathBuf,
    pub enabled: bool,
    /// Best icon of at least 32px (the largest one when none is that big).
    pub icon: Option<PathBuf>,
    /// `action.default_popup` (MV3) or `browser_action`/`page_action` (MV2).
    pub popup: Option<String>,
    pub permissions: Vec<String>,
    pub host_permissions: Vec<String>,
    /// `background` entry, run lazily in a hidden WebView.
    pub background: Option<background::Background>,
    /// The manifest declares an `action`, `browser_action` or `page_action`: the extension has
    /// a toolbar button, with or without a popup.
    pub has_action: bool,
}

#[derive(Debug)]
pub enum ExtError {
    Io(io::Error),
    BadPackage(String),
    BadManifest(String),
    Unsupported(String),
}

impl fmt::Display for ExtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExtError::Io(e) => write!(f, "I/O error: {e}"),
            ExtError::BadPackage(m) => write!(f, "bad extension package: {m}"),
            ExtError::BadManifest(m) => write!(f, "bad manifest: {m}"),
            ExtError::Unsupported(m) => write!(f, "unsupported: {m}"),
        }
    }
}

impl std::error::Error for ExtError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ExtError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for ExtError {
    fn from(e: io::Error) -> Self {
        ExtError::Io(e)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Injection {
    pub ext_id: String,
    pub js: String,
    pub css: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabInfo {
    pub id: u64,
    pub url: String,
    pub title: String,
}

/// Which kind of context a bridge call comes from. Decided by the browser from the WebView
/// that issued the request, never from what the page says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Caller {
    /// Library callers and tests: not restricted.
    #[default]
    Unknown,
    Background,
    Popup,
    /// A content script, which runs in the page's own JS world.
    Content,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RpcContext {
    pub tab: Option<TabInfo>,
    pub active_tab: Option<TabInfo>,
    pub sender_url: String,
    pub caller: Caller,
    /// The page's own key for its document (`t<key>` top frame, `s<key>` other); it only
    /// separates documents of one tab, the tab itself comes from the browser.
    pub ctx_key: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    OpenTab { url: String, active: bool },
    ClosePopup,
    UpdateActiveTab { url: String },
    CloseTab { tab: u64 },
    /// Run `script` in the page of `tab`. The text contains `EXEC_TOKEN_PLACEHOLDER`, which the
    /// host replaces with the one-shot token the script reports its result with.
    EvalInTab { tab: u64, eid: u64, script: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct RpcResult {
    pub value: Result<Value, String>,
    pub effects: Vec<Effect>,
}

pub(crate) struct ExtData {
    pub(crate) manifest: Value,
    pub(crate) localized: Value,
    pub(crate) messages: Messages,
    pub(crate) scripts: Vec<ContentScript>,
    pub(crate) war: WebAccessible,
    pub(crate) storage: Storage,
    pub(crate) dnr: ExtDnr,
    pub(crate) badge: HashMap<Option<u64>, String>,
    pub(crate) unpacked: bool,
    pub(crate) bg: hub::BgData,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    enabled: BTreeMap<String, bool>,
}

pub struct ExtensionManager {
    extensions_dir: PathBuf,
    storage_dir: PathBuf,
    lang: String,
    list: Vec<Extension>,
    data: HashMap<String, ExtData>,
    state: State,
    unpacked: Vec<PathBuf>,
    tabs: Vec<TabEntry>,
    tabs_seen: bool,
    commands: Vec<BgCommand>,
}

fn stamp() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{}-{nanos}", std::process::id())
}

fn not_found(id: &str) -> ExtError {
    ExtError::Io(io::Error::new(
        io::ErrorKind::NotFound,
        format!("no such extension: {id}"),
    ))
}

impl ExtensionManager {
    /// Loads installed (`extensions_dir/<id>/`) and unpacked extensions. Bad entries are skipped
    /// with a warning.
    pub fn load(extensions_dir: &Path, storage_dir: &Path) -> ExtensionManager {
        for d in [extensions_dir, storage_dir] {
            if let Err(e) = fs::create_dir_all(d) {
                log::warn!("cannot create {}: {e}", d.display());
            }
        }
        let state = fs::read_to_string(extensions_dir.join("state.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let unpacked: Vec<PathBuf> = fs::read_to_string(extensions_dir.join("unpacked.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<String>>(&t).ok())
            .unwrap_or_default()
            .into_iter()
            .map(PathBuf::from)
            .collect();
        let mut m = ExtensionManager {
            extensions_dir: extensions_dir.to_path_buf(),
            storage_dir: storage_dir.to_path_buf(),
            lang: "en".into(),
            list: Vec::new(),
            data: HashMap::new(),
            state,
            unpacked,
            tabs: Vec::new(),
            tabs_seen: false,
            commands: Vec::new(),
        };
        let mut packed = Vec::new();
        if let Ok(rd) = fs::read_dir(extensions_dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with(".install-") || name.starts_with(".old-") {
                    let _ = fs::remove_dir_all(e.path());
                } else if manifest::valid_id(&name) && e.path().is_dir() {
                    packed.push((name, e.path()));
                }
            }
        }
        packed.sort();
        for (id, path) in packed {
            match m.build(&path, &id, false) {
                Ok((ext, data)) => m.register(ext, data),
                Err(e) => log::warn!("skipping extension {id}: {e}"),
            }
        }
        for path in m.unpacked.clone() {
            let id = fs::read(path.join("manifest.json"))
                .map_err(ExtError::from)
                .and_then(|b| manifest::parse(&b))
                .map(|raw| manifest::derive_id(&raw, None, &path));
            match id.and_then(|id| m.build(&path, &id, true)) {
                Ok((ext, data)) => {
                    if m.data.contains_key(&ext.id) {
                        log::warn!(
                            "duplicate extension id {}, skipping {}",
                            ext.id,
                            path.display()
                        );
                    } else {
                        m.register(ext, data);
                    }
                }
                Err(e) => log::warn!("skipping unpacked extension {}: {e}", path.display()),
            }
        }
        m.list.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        m
    }

    fn build(
        &self,
        dir: &Path,
        id: &str,
        unpacked: bool,
    ) -> Result<(Extension, ExtData), ExtError> {
        let bytes = fs::read(dir.join("manifest.json")).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                ExtError::BadManifest("manifest.json not found".into())
            } else {
                ExtError::Io(e)
            }
        })?;
        let raw = manifest::parse(&bytes)?;
        let messages = i18n::load_messages(dir, manifest::default_locale(&raw), &self.lang);
        let localized = manifest::localize(&raw, &messages);
        let ext = Self::describe(
            dir,
            id,
            &raw,
            &localized,
            self.state.enabled.get(id).copied().unwrap_or(true),
        );
        let data = ExtData {
            bg: hub::BgData::load(id, &raw, unpacked, &self.storage_dir),
            scripts: content::parse_content_scripts(&raw),
            war: WebAccessible::parse(&localized),
            storage: Storage::load(self.storage_dir.join(format!("{id}.json"))),
            dnr: ExtDnr::load(dir, &raw, self.storage_dir.join(format!("{id}.dnr.json"))),
            badge: HashMap::new(),
            unpacked,
            manifest: raw,
            localized,
            messages,
        };
        Ok((ext, data))
    }

    fn describe(dir: &Path, id: &str, raw: &Value, localized: &Value, enabled: bool) -> Extension {
        let (permissions, host_permissions) = manifest::permissions(localized);
        let mut name = manifest::str_field(localized, "name");
        if name.trim().is_empty() {
            name = manifest::str_field(raw, "name");
        }
        Extension {
            id: id.to_string(),
            name,
            version: manifest::str_field(localized, "version"),
            description: manifest::str_field(localized, "description"),
            manifest_version: manifest::manifest_version(raw),
            dir: dir.to_path_buf(),
            enabled,
            icon: manifest::icon(dir, raw),
            popup: manifest::popup(localized),
            permissions,
            host_permissions,
            background: background::parse(raw),
            has_action: ["action", "browser_action", "page_action"]
                .iter()
                .any(|k| raw.get(*k).is_some_and(Value::is_object)),
        }
    }

    /// Adds or replaces an extension, keeping the list position of a replaced one.
    fn register(&mut self, ext: Extension, data: ExtData) {
        if let Some(mut old) = self.data.remove(&ext.id) {
            if let Err(e) = old.storage.flush() {
                log::warn!("flushing storage of {}: {e}", ext.id);
            }
            self.retire_background(&ext.id, &mut old);
        }
        match self.list.iter().position(|e| e.id == ext.id) {
            Some(i) => self.list[i] = ext.clone(),
            None => self.list.push(ext.clone()),
        }
        self.data.insert(ext.id, data);
    }

    fn save_state(&self) -> io::Result<()> {
        let data = serde_json::to_vec_pretty(&self.state).map_err(io::Error::other)?;
        util::write_atomic(&self.extensions_dir.join("state.json"), &data)
    }

    fn save_unpacked(&self) -> io::Result<()> {
        let paths: Vec<String> = self
            .unpacked
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let data = serde_json::to_vec_pretty(&paths).map_err(io::Error::other)?;
        util::write_atomic(&self.extensions_dir.join("unpacked.json"), &data)
    }

    /// Language used for `_locales` lookups and `__MSG_x__` substitution (default `en`).
    pub fn set_ui_language(&mut self, lang: &str) {
        self.lang = lang.to_string();
        for ext in &mut self.list {
            let Some(d) = self.data.get_mut(&ext.id) else {
                continue;
            };
            d.messages =
                i18n::load_messages(&ext.dir, manifest::default_locale(&d.manifest), &self.lang);
            d.localized = manifest::localize(&d.manifest, &d.messages);
            d.war = WebAccessible::parse(&d.localized);
            *ext = Self::describe(&ext.dir, &ext.id, &d.manifest, &d.localized, ext.enabled);
        }
    }

    /// Installs a `.crx` (CRX2/CRX3), `.xpi` or `.zip`. Reinstalling replaces the files and keeps
    /// the enabled flag and storage.
    pub fn install_file(&mut self, path: &Path) -> Result<String, ExtError> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if !matches!(ext.as_str(), "crx" | "xpi" | "zip") {
            return Err(ExtError::Unsupported(format!(
                "unknown package type: {}",
                path.display()
            )));
        }
        if fs::metadata(path)?.len() > package::MAX_PACKAGE_BYTES {
            return Err(ExtError::BadPackage("package is too large".into()));
        }
        let bytes = fs::read(path)?;
        let pkg = package::split(&bytes)?;
        let source = path.canonicalize()?;

        fs::create_dir_all(&self.extensions_dir)?;
        let tmp = self.extensions_dir.join(format!(".install-{}", stamp()));
        fs::create_dir_all(&tmp)?;
        let result = self.install_extracted(&pkg, &tmp, &source);
        if result.is_err() {
            let _ = fs::remove_dir_all(&tmp);
        }
        result
    }

    fn install_extracted(
        &mut self,
        pkg: &package::Package<'_>,
        tmp: &Path,
        source: &Path,
    ) -> Result<String, ExtError> {
        package::extract(pkg.zip, tmp)?;
        let raw = match fs::read(tmp.join("manifest.json")) {
            Ok(b) => manifest::parse(&b)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(ExtError::BadPackage("manifest.json missing".into()));
            }
            Err(e) => return Err(e.into()),
        };
        let id = manifest::derive_id(&raw, pkg.crx_id.clone(), source);
        if self.data.get(&id).is_some_and(|d| d.unpacked) {
            return Err(ExtError::Unsupported(format!(
                "id {id} belongs to an unpacked extension; uninstall it first"
            )));
        }
        let final_dir = self.extensions_dir.join(&id);
        let backup = self.extensions_dir.join(format!(".old-{id}-{}", stamp()));
        let had_old = final_dir.exists();
        if had_old {
            fs::rename(&final_dir, &backup)?;
        }
        if let Err(e) = fs::rename(tmp, &final_dir) {
            if had_old {
                let _ = fs::rename(&backup, &final_dir);
            }
            return Err(e.into());
        }
        if had_old {
            let _ = fs::remove_dir_all(&backup);
        }
        match self.build(&final_dir, &id, false) {
            Ok((ext, data)) => {
                self.register(ext, data);
                self.arm_install(&id);
                Ok(id)
            }
            Err(e) => {
                let _ = fs::remove_dir_all(&final_dir);
                Err(e)
            }
        }
    }

    /// Registers a directory in place; the extension keeps referencing it.
    pub fn install_unpacked(&mut self, dir: &Path) -> Result<String, ExtError> {
        let dir = dir.canonicalize()?;
        let bytes = fs::read(dir.join("manifest.json")).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                ExtError::BadManifest("manifest.json not found".into())
            } else {
                ExtError::Io(e)
            }
        })?;
        let raw = manifest::parse(&bytes)?;
        let id = manifest::derive_id(&raw, None, &dir);
        if self.data.get(&id).is_some_and(|d| !d.unpacked) {
            return Err(ExtError::Unsupported(format!(
                "id {id} belongs to an installed package; uninstall it first"
            )));
        }
        let (ext, data) = self.build(&dir, &id, true)?;
        self.register(ext, data);
        self.arm_install(&id);
        if !self.unpacked.contains(&dir) {
            self.unpacked.push(dir);
        }
        self.save_unpacked()?;
        Ok(id)
    }

    /// Removes the extension, its storage and its dynamic rules. Unpacked directories are left
    /// in place.
    pub fn uninstall(&mut self, id: &str) -> Result<(), ExtError> {
        let Some(pos) = self.list.iter().position(|e| e.id == id) else {
            return Err(not_found(id));
        };
        let unpacked = self.data.get(id).is_some_and(|d| d.unpacked);
        // Delete the files first: when that fails the extension stays installed and listed.
        if !unpacked
            && manifest::valid_id(id)
            && let Err(e) = fs::remove_dir_all(self.extensions_dir.join(id))
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(e.into());
        }
        let ext = self.list.remove(pos);
        if let Some(mut d) = self.data.remove(id) {
            let _ = fs::remove_file(d.storage.path());
            d.dnr.remove_files();
            d.bg.remove_files();
            self.retire_background(id, &mut d);
        }
        if unpacked {
            self.unpacked.retain(|p| *p != ext.dir);
            self.save_unpacked()?;
        }
        if self.state.enabled.remove(id).is_some() {
            self.save_state()?;
        }
        Ok(())
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<(), ExtError> {
        let ext = self
            .list
            .iter_mut()
            .find(|e| e.id == id)
            .ok_or_else(|| not_found(id))?;
        ext.enabled = enabled;
        self.state.enabled.insert(id.to_string(), enabled);
        self.save_state()?;
        self.enabled_changed(id, enabled);
        Ok(())
    }

    pub fn list(&self) -> &[Extension] {
        &self.list
    }

    pub fn get(&self, id: &str) -> Option<&Extension> {
        self.list.iter().find(|e| e.id == id)
    }

    fn enabled_with_data(&self, id: &str) -> Option<(&Extension, &ExtData)> {
        let ext = self.get(id).filter(|e| e.enabled)?;
        Some((ext, self.data.get(id)?))
    }

    /// Scripts and styles of enabled extensions for a main-frame navigation to `page_url`.
    ///
    /// Entries that match `page_url` and all `all_frames` entries (which may match iframes) are
    /// wrapped with runtime checks. File contents are read on every call.
    pub fn content_injections(
        &self,
        page_url: &Url,
        rpc_base: &str,
        token_for: &dyn Fn(&str) -> String,
    ) -> Vec<Injection> {
        let url = page_url.as_str();
        let mut out = Vec::new();
        for ext in self.list.iter().filter(|e| e.enabled) {
            let Some(d) = self.data.get(&ext.id) else {
                continue;
            };
            if !d
                .scripts
                .iter()
                .any(|s| s.all_frames || s.matcher.is_match(url))
            {
                continue;
            }
            let token = token_for(&ext.id);
            let ctx = js::ScriptCtx {
                id: &ext.id,
                lang: &self.lang,
                messages: &d.messages,
                manifest: &d.localized,
                rpc_base,
                token: &token,
            };
            let built = js::build_content(&ctx, &ext.dir, &d.scripts, url);
            if built.js.is_empty() && built.css.trim().is_empty() {
                continue;
            }
            out.push(Injection {
                ext_id: ext.id.clone(),
                js: built.js,
                css: built.css,
            });
        }
        out
    }

    /// Script for `chrome-extension://` pages: defines `window.chrome`, `window.browser` and
    /// `window.close()`. Empty for unknown or disabled extensions.
    pub fn page_shim(&self, ext_id: &str, rpc_base: &str, token: &str) -> String {
        let Some((ext, d)) = self.enabled_with_data(ext_id) else {
            return String::new();
        };
        js::page_shim(&js::ScriptCtx {
            id: &ext.id,
            lang: &self.lang,
            messages: &d.messages,
            manifest: &d.localized,
            rpc_base,
            token,
        })
    }

    /// Script for the hidden background page: the page shim plus the worker globals
    /// (`self`, `importScripts`, `install`/`activate`). Empty for extensions without one.
    pub fn background_shim(&self, ext_id: &str, rpc_base: &str, token: &str) -> String {
        let Some((ext, d)) = self.enabled_with_data(ext_id) else {
            return String::new();
        };
        let Some(bg) = &ext.background else {
            return String::new();
        };
        js::background_shim(
            &js::ScriptCtx {
                id: &ext.id,
                lang: &self.lang,
                messages: &d.messages,
                manifest: &d.localized,
                rpc_base,
                token,
            },
            bg.is_worker(),
        )
    }

    /// Evaluates declarativeNetRequest rules of all enabled extensions.
    ///
    /// Per extension the best rule wins (see [`dnr`]). Across extensions any block wins, then the
    /// first redirect or upgrade; an allow only silences its own extension.
    pub fn check_request(&self, req: &NetRequest) -> NetAction {
        let mut ctx: Option<Ctx> = None;
        let mut action = NetAction::None;
        for ext in self.list.iter().filter(|e| e.enabled) {
            let Some(d) = self.data.get(&ext.id) else {
                continue;
            };
            if d.dnr.is_empty() {
                continue;
            }
            let ctx = ctx.get_or_insert_with(|| Ctx::new(req));
            match d.dnr.decide(ctx, &ext.id) {
                Decision::Pass => {}
                Decision::Block => return NetAction::Block,
                Decision::Act(a) => {
                    if action == NetAction::None {
                        action = a;
                    }
                }
            }
        }
        action
    }

    /// Serves `chrome-extension://<ext_id>/<path>`.
    ///
    /// `path` may be percent-encoded and may start with one `/`. Traversal (`..`, also
    /// percent-encoded), absolute paths, backslashes, NUL and symlinks leading outside the
    /// extension directory yield `None`. Other origins only get `web_accessible_resources`.
    /// MIME types are bare (no charset parameter).
    pub fn resource(
        &self,
        ext_id: &str,
        path: &str,
        initiator: Option<&Url>,
    ) -> Option<(Vec<u8>, String)> {
        let (ext, d) = self.enabled_with_data(ext_id)?;
        let path = path.split(['?', '#']).next().unwrap_or("");
        let decoded = util::percent_decode(path)?;
        let comps = util::clean_rel(&decoded, true)?;
        if comps.is_empty() {
            return None;
        }
        let rel = comps.join("/");
        if let Some(init) = initiator {
            let same = init.scheme() == "chrome-extension" && init.host_str() == Some(ext_id);
            if !same && !d.war.allows(&rel, init) {
                return None;
            }
        }
        if rel == background::GENERATED_PAGE
            && let Some(html) = ext.background.as_ref().and_then(background::generated_page)
        {
            return Some((html.into_bytes(), "text/html".into()));
        }
        let file = util::resolve_in(&ext.dir, &rel)?;
        if !file.is_file() {
            return None;
        }
        let bytes = fs::read(&file).ok()?;
        Some((bytes, mime_for(&file)))
    }

    /// Badge text last set through `action.setBadgeText` (tab-specific, else global, else empty).
    pub fn badge_text(&self, ext_id: &str, tab: Option<u64>) -> String {
        self.data
            .get(ext_id)
            .and_then(|d| {
                tab.and_then(|t| d.badge.get(&Some(t)))
                    .or_else(|| d.badge.get(&None))
            })
            .cloned()
            .unwrap_or_default()
    }

    /// Writes dirty storage to disk (call on a timer and on exit). Tries every extension and
    /// returns the first error.
    pub fn flush(&mut self) -> io::Result<()> {
        let mut first = None;
        for (id, d) in &mut self.data {
            if let Err(e) = d.storage.flush() {
                log::warn!("flushing storage of {id}: {e}");
                first.get_or_insert(e);
            }
            d.bg.save_if_dirty();
        }
        first.map_or(Ok(()), Err)
    }
}

fn mime_for(path: &Path) -> String {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("js" | "mjs") => "text/javascript".into(),
        Some("html" | "htm") => "text/html".into(),
        Some("css") => "text/css".into(),
        Some("json") => "application/json".into(),
        Some("svg") => "image/svg+xml".into(),
        Some("wasm") => "application/wasm".into(),
        _ => mime_guess::from_path(path)
            .first_or_octet_stream()
            .essence_str()
            .to_string(),
    }
}
