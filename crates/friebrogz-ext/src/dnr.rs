//! declarativeNetRequest: rule parsing, compilation and matching.
//!
//! Within one extension the winner is the highest priority; ties go allow > allowAllRequests >
//! block > upgradeScheme > redirect. `modifyHeaders` and redirect `transform` rules are skipped
//! with a warning. `allowAllRequests` is treated as `allow` for the request it matches, since
//! the engine keeps no per-frame state.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use regex::{Regex, RegexBuilder};
use serde_json::Value;
use url::Url;

use crate::util;

/// Maximum number of dynamic rules per extension.
pub const MAX_DYNAMIC_RULES: usize = 30_000;

/// Maximum number of rules with a `regexFilter`: per static ruleset, and for the dynamic rules.
/// Each compiled regex may use up to 1 MiB (`size_limit`), so an unbounded count would let one
/// extension take gigabytes. Chrome allows 1000 per extension.
pub const MAX_REGEX_RULES: usize = 1000;

/// Whether a rule's JSON has a `regexFilter` condition (checked before it is compiled).
fn is_regex_rule(v: &Value) -> bool {
    v.get("condition")
        .and_then(|c| c.get("regexFilter"))
        .is_some()
}

/// Schemes a redirect may point to. `javascript:`, `file:`, `blob:` and the like are refused, both
/// when the rule is parsed and for the final URL of a `regexSubstitution`.
fn redirect_scheme_allowed(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https" | "data" | "chrome-extension")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResourceType {
    MainFrame,
    SubFrame,
    Stylesheet,
    Script,
    Image,
    Font,
    Object,
    Xmlhttprequest,
    Ping,
    Media,
    Websocket,
    Other,
}

impl ResourceType {
    fn bit(self) -> u16 {
        1 << (self as u16)
    }
}

const ALL_TYPES: u16 = (1 << 12) - 1;
const MAIN_FRAME_BIT: u16 = 1;

/// `Ok(None)` for names that are valid but never produced by the browser.
fn parse_type(name: &str) -> Result<Option<ResourceType>, String> {
    use ResourceType::*;
    Ok(Some(match name {
        "main_frame" => MainFrame,
        "sub_frame" => SubFrame,
        "stylesheet" => Stylesheet,
        "script" => Script,
        "image" => Image,
        "font" => Font,
        "object" => Object,
        "xmlhttprequest" => Xmlhttprequest,
        "ping" => Ping,
        "media" => Media,
        "websocket" => Websocket,
        "other" => Other,
        "csp_report" | "webtransport" | "webbundle" => return Ok(None),
        other => return Err(format!("unknown resource type {other:?}")),
    }))
}

fn type_mask(list: &Value) -> Result<u16, String> {
    let mut mask = 0;
    for name in list.as_array().ok_or("resource types must be an array")? {
        let name = name.as_str().ok_or("resource type must be a string")?;
        if let Some(t) = parse_type(name)? {
            mask |= t.bit();
        }
    }
    Ok(mask)
}

pub struct NetRequest<'a> {
    pub url: &'a Url,
    pub initiator: Option<&'a Url>,
    pub kind: ResourceType,
    pub method: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub enum NetAction {
    None,
    Block,
    Redirect(Url),
    Upgrade(Url),
}

/// The outcome of one extension's rules for a request.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// No rule matched, or an allow rule won.
    Pass,
    Block,
    Act(NetAction),
}

#[derive(Debug)]
enum Redirect {
    Url(Url),
    ExtPath(String),
    Subst(String),
}

#[derive(Debug)]
enum Action {
    Allow,
    AllowAll,
    Block,
    Upgrade,
    Redirect(Redirect),
}

impl Action {
    fn rank(&self) -> u8 {
        match self {
            Action::Allow => 5,
            Action::AllowAll => 4,
            Action::Block => 3,
            Action::Upgrade => 2,
            Action::Redirect(_) => 1,
        }
    }
}

#[derive(Debug)]
enum Filter {
    Any,
    Url {
        re: Regex,
        /// Longest literal run of the filter, lowercased when the filter is case-insensitive.
        literal: Option<String>,
        lower: bool,
    },
    Regex(Regex),
}

#[derive(Debug)]
struct Cond {
    filter: Filter,
    types: u16,
    methods: Vec<String>,
    ex_methods: Vec<String>,
    req_domains: Vec<String>,
    ex_req_domains: Vec<String>,
    init_domains: Vec<String>,
    ex_init_domains: Vec<String>,
    /// `Some(true)` = third party only, `Some(false)` = first party only.
    third_party: Option<bool>,
}

#[derive(Debug)]
pub struct Rule {
    pub id: u64,
    pub priority: i64,
    action: Action,
    cond: Cond,
}

pub(crate) struct Ctx<'a> {
    url: &'a Url,
    /// URL text without the fragment.
    s: &'a str,
    host: &'a str,
    kind: ResourceType,
    method: &'a str,
    init_host: Option<&'a str>,
    lower: OnceCell<String>,
}

impl<'a> Ctx<'a> {
    pub(crate) fn new(req: &NetRequest<'a>) -> Ctx<'a> {
        Ctx {
            url: req.url,
            s: crate::pattern::strip_fragment(req.url.as_str()),
            host: req.url.host_str().unwrap_or(""),
            kind: req.kind,
            method: req.method,
            init_host: req.initiator.and_then(Url::host_str),
            lower: OnceCell::new(),
        }
    }

    fn lower(&self) -> &str {
        self.lower.get_or_init(|| self.s.to_ascii_lowercase())
    }
}

fn host_in(host: &str, list: &[String]) -> bool {
    list.iter().any(|d| {
        host == d
            || (host.len() > d.len()
                && host.ends_with(d.as_str())
                && host.as_bytes()[host.len() - d.len() - 1] == b'.')
    })
}

/// Approximate registrable domain (no public suffix list: two labels, three for common
/// `co.uk`-style suffixes).
fn registrable(host: &str) -> &str {
    if host.contains(':') || host.parse::<Ipv4Addr>().is_ok() {
        return host;
    }
    let parts: Vec<&str> = host.split('.').collect();
    let n = parts.len();
    if n <= 2 {
        return host;
    }
    let two_level = parts[n - 1].len() == 2
        && matches!(
            parts[n - 2],
            "co" | "com" | "org" | "net" | "gov" | "edu" | "ac" | "or" | "ne" | "go"
        );
    let take = if two_level { 3 } else { 2 };
    let tail: usize = parts[n - take..].iter().map(|p| p.len()).sum::<usize>() + (take - 1);
    &host[host.len() - tail..]
}

impl Cond {
    fn matches(&self, ctx: &Ctx) -> bool {
        if self.types & ctx.kind.bit() == 0 {
            return false;
        }
        if !self.methods.is_empty()
            && !self
                .methods
                .iter()
                .any(|m| m.eq_ignore_ascii_case(ctx.method))
        {
            return false;
        }
        if self
            .ex_methods
            .iter()
            .any(|m| m.eq_ignore_ascii_case(ctx.method))
        {
            return false;
        }
        if !self.req_domains.is_empty() && !host_in(ctx.host, &self.req_domains) {
            return false;
        }
        if host_in(ctx.host, &self.ex_req_domains) {
            return false;
        }
        if !self.init_domains.is_empty()
            && !ctx
                .init_host
                .is_some_and(|h| host_in(h, &self.init_domains))
        {
            return false;
        }
        if ctx
            .init_host
            .is_some_and(|h| host_in(h, &self.ex_init_domains))
        {
            return false;
        }
        if let Some(want_third) = self.third_party {
            let third = ctx
                .init_host
                .is_some_and(|h| registrable(h) != registrable(ctx.host));
            if third != want_third {
                return false;
            }
        }
        match &self.filter {
            Filter::Any => true,
            Filter::Regex(re) => re.is_match(ctx.s),
            Filter::Url { re, literal, lower } => {
                if let Some(l) = literal {
                    let hay = if *lower { ctx.lower() } else { ctx.s };
                    if !hay.contains(l.as_str()) {
                        return false;
                    }
                }
                re.is_match(ctx.s)
            }
        }
    }
}

const DOMAIN_ANCHOR: &str = r"^[a-zA-Z][a-zA-Z0-9+.-]*://(?:[^/?#@]*@)?(?:[^/?#]*\.)?";
const SEPARATOR: &str = r"(?:[^a-zA-Z0-9_.%-]|$)";

/// Compiles a `urlFilter` (`||`, `|`, `^`, `*`) to a regex and a literal prefilter.
fn compile_url_filter(filter: &str, case_sensitive: bool) -> Result<Filter, String> {
    let mut body = filter;
    let mut re = String::new();
    if !case_sensitive {
        re.push_str("(?i)");
    }
    if let Some(rest) = body.strip_prefix("||") {
        re.push_str(DOMAIN_ANCHOR);
        body = rest;
    } else if let Some(rest) = body.strip_prefix('|') {
        re.push('^');
        body = rest;
    }
    let anchored_end = body.ends_with('|');
    if anchored_end {
        body = &body[..body.len() - 1];
    }
    for c in body.chars() {
        match c {
            '*' => re.push_str(".*"),
            '^' => re.push_str(SEPARATOR),
            c => re.push_str(&regex::escape(c.encode_utf8(&mut [0; 4]))),
        }
    }
    if anchored_end {
        re.push('$');
    }
    let re = RegexBuilder::new(&re)
        .size_limit(1 << 20)
        .build()
        .map_err(|e| format!("invalid urlFilter {filter:?}: {e}"))?;
    let literal = filter
        .split(['*', '^', '|'])
        .max_by_key(|s| s.len())
        .filter(|s| s.len() >= 3)
        .map(|s| {
            if case_sensitive {
                s.to_string()
            } else {
                s.to_ascii_lowercase()
            }
        });
    Ok(Filter::Url {
        re,
        literal,
        lower: !case_sensitive,
    })
}

fn lower_list(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_ascii_lowercase()))
                .collect()
        })
        .unwrap_or_default()
}

static NULL: Value = Value::Null;

/// Parses one rule. `Ok(None)` means a valid rule that is not supported and was skipped.
pub fn parse_rule(v: &Value) -> Result<Option<Rule>, String> {
    let id = v
        .get("id")
        .and_then(Value::as_u64)
        .filter(|n| *n >= 1)
        .ok_or("rule id must be a positive integer")?;
    let priority = match v.get("priority") {
        None => 1,
        Some(p) => p
            .as_i64()
            .filter(|n| *n >= 1)
            .ok_or_else(|| format!("rule {id}: invalid priority"))?,
    };
    let action_v = v
        .get("action")
        .ok_or_else(|| format!("rule {id}: missing action"))?;
    let ty = action_v
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("rule {id}: missing action type"))?;
    let cond_v = v.get("condition").unwrap_or(&NULL);
    let filter_regex = cond_v.get("regexFilter").and_then(Value::as_str);
    let filter_url = cond_v.get("urlFilter").and_then(Value::as_str);
    if filter_regex.is_some() && filter_url.is_some() {
        return Err(format!(
            "rule {id}: urlFilter and regexFilter are exclusive"
        ));
    }

    let action = match ty {
        "block" => Action::Block,
        "allow" => Action::Allow,
        "allowAllRequests" => Action::AllowAll,
        "upgradeScheme" => Action::Upgrade,
        "modifyHeaders" => {
            log::warn!("declarativeNetRequest rule {id}: modifyHeaders is not supported, skipped");
            return Ok(None);
        }
        "redirect" => {
            let r = action_v
                .get("redirect")
                .ok_or_else(|| format!("rule {id}: redirect action needs a redirect"))?;
            if r.get("transform").is_some() {
                log::warn!(
                    "declarativeNetRequest rule {id}: redirect transform is not supported, skipped"
                );
                return Ok(None);
            }
            if let Some(u) = r.get("url").and_then(Value::as_str) {
                let url = Url::parse(u).map_err(|e| format!("rule {id}: bad redirect url: {e}"))?;
                if !redirect_scheme_allowed(&url) {
                    return Err(format!(
                        "rule {id}: redirects to {}: URLs are not allowed",
                        url.scheme()
                    ));
                }
                Action::Redirect(Redirect::Url(url))
            } else if let Some(p) = r.get("extensionPath").and_then(Value::as_str) {
                Action::Redirect(Redirect::ExtPath(p.to_string()))
            } else if let Some(t) = r.get("regexSubstitution").and_then(Value::as_str) {
                if filter_regex.is_none() {
                    return Err(format!("rule {id}: regexSubstitution needs regexFilter"));
                }
                Action::Redirect(Redirect::Subst(t.to_string()))
            } else {
                return Err(format!("rule {id}: empty redirect"));
            }
        }
        other => return Err(format!("rule {id}: unknown action type {other:?}")),
    };

    let case_sensitive = cond_v
        .get("isUrlFilterCaseSensitive")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let filter = if let Some(r) = filter_regex {
        Filter::Regex(
            RegexBuilder::new(r)
                .case_insensitive(!case_sensitive)
                .size_limit(1 << 20)
                .build()
                .map_err(|e| format!("rule {id}: invalid regexFilter: {e}"))?,
        )
    } else if let Some(f) = filter_url.filter(|f| !f.is_empty()) {
        compile_url_filter(f, case_sensitive).map_err(|e| format!("rule {id}: {e}"))?
    } else {
        Filter::Any
    };

    let included = cond_v.get("resourceTypes");
    let excluded = cond_v.get("excludedResourceTypes");
    let base = match (included, excluded) {
        (Some(i), _) => type_mask(i).map_err(|e| format!("rule {id}: {e}"))?,
        (None, Some(_)) => ALL_TYPES,
        (None, None) => ALL_TYPES & !MAIN_FRAME_BIT,
    };
    let ex = match excluded {
        Some(e) => type_mask(e).map_err(|e| format!("rule {id}: {e}"))?,
        None => 0,
    };
    let third_party = match cond_v.get("domainType").and_then(Value::as_str) {
        None => None,
        Some("thirdParty") => Some(true),
        Some("firstParty") => Some(false),
        Some(other) => return Err(format!("rule {id}: unknown domainType {other:?}")),
    };
    let mut init_domains = lower_list(cond_v.get("initiatorDomains"));
    init_domains.extend(lower_list(cond_v.get("domains")));
    let mut ex_init_domains = lower_list(cond_v.get("excludedInitiatorDomains"));
    ex_init_domains.extend(lower_list(cond_v.get("excludedDomains")));

    Ok(Some(Rule {
        id,
        priority,
        action,
        cond: Cond {
            filter,
            types: base & !ex,
            methods: lower_list(cond_v.get("requestMethods")),
            ex_methods: lower_list(cond_v.get("excludedRequestMethods")),
            req_domains: lower_list(cond_v.get("requestDomains")),
            ex_req_domains: lower_list(cond_v.get("excludedRequestDomains")),
            init_domains,
            ex_init_domains,
            third_party,
        },
    }))
}

/// Rules plus an index by `requestDomains`.
#[derive(Debug, Default)]
pub struct RuleSet {
    rules: Vec<Rule>,
    generic: Vec<usize>,
    by_domain: HashMap<String, Vec<usize>>,
}

impl RuleSet {
    pub fn new(rules: Vec<Rule>) -> RuleSet {
        let mut generic = Vec::new();
        let mut by_domain: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, r) in rules.iter().enumerate() {
            if r.cond.req_domains.is_empty() {
                generic.push(i);
            } else {
                for d in &r.cond.req_domains {
                    by_domain.entry(d.clone()).or_default().push(i);
                }
            }
        }
        RuleSet {
            rules,
            generic,
            by_domain,
        }
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    fn best(&self, ctx: &Ctx) -> Option<&Rule> {
        let mut best: Option<&Rule> = None;
        let mut consider = |i: usize| {
            let r = &self.rules[i];
            if let Some(b) = best
                && (r.priority, r.action.rank()) <= (b.priority, b.action.rank())
            {
                return;
            }
            if matches!(r.action, Action::Upgrade)
                && !matches!(ctx.url.scheme(), "http" | "ws" | "ftp")
            {
                return;
            }
            if r.cond.matches(ctx) {
                best = Some(r);
            }
        };
        for &i in &self.generic {
            consider(i);
        }
        if !self.by_domain.is_empty() {
            let mut h = ctx.host;
            loop {
                if let Some(v) = self.by_domain.get(h) {
                    for &i in v {
                        consider(i);
                    }
                }
                match h.find('.') {
                    Some(p) => h = &h[p + 1..],
                    None => break,
                }
            }
        }
        best
    }
}

fn resolve_redirect(rule: &Rule, r: &Redirect, ctx: &Ctx, ext_id: &str) -> Option<Url> {
    let target = match r {
        Redirect::Url(u) => u.clone(),
        Redirect::ExtPath(p) => Url::parse(&format!(
            "chrome-extension://{ext_id}/{}",
            p.trim_start_matches('/')
        ))
        .ok()?,
        Redirect::Subst(tpl) => {
            let Filter::Regex(re) = &rule.cond.filter else {
                return None;
            };
            let caps = re.captures(ctx.s)?;
            let mut out = String::new();
            let mut chars = tpl.chars();
            while let Some(c) = chars.next() {
                if c != '\\' {
                    out.push(c);
                    continue;
                }
                match chars.next() {
                    Some(d) if d.is_ascii_digit() => {
                        let n = d as usize - '0' as usize;
                        out.push_str(caps.get(n).map_or("", |m| m.as_str()));
                    }
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            }
            Url::parse(&out).ok()?
        }
    };
    (redirect_scheme_allowed(&target) && target != *ctx.url).then_some(target)
}

fn upgrade(url: &Url) -> Option<Url> {
    let new_scheme = match url.scheme() {
        "http" | "ftp" => "https",
        "ws" => "wss",
        _ => return None,
    };
    let mut u = url.clone();
    u.set_scheme(new_scheme).ok()?;
    Some(u)
}

/// Static and dynamic rules of one extension.
#[derive(Debug, Default)]
pub struct ExtDnr {
    pub enabled_rulesets: Vec<String>,
    static_set: RuleSet,
    dynamic_raw: Vec<Value>,
    dynamic: RuleSet,
    dynamic_path: PathBuf,
}

fn rule_id(v: &Value) -> Option<u64> {
    v.get("id").and_then(Value::as_u64)
}

fn compile_all(raw: &[Value], origin: &str) -> Vec<Rule> {
    let mut out = Vec::new();
    let mut regex_rules = 0usize;
    for r in raw {
        if is_regex_rule(r) {
            regex_rules += 1;
            if regex_rules > MAX_REGEX_RULES {
                if regex_rules == MAX_REGEX_RULES + 1 {
                    log::warn!(
                        "{origin}: more than {MAX_REGEX_RULES} regexFilter rules, the rest are skipped"
                    );
                }
                continue;
            }
        }
        match parse_rule(r) {
            Ok(Some(rule)) => out.push(rule),
            Ok(None) => {}
            Err(e) => log::warn!("{origin}: {e}"),
        }
    }
    out
}

impl ExtDnr {
    /// Loads the enabled static rulesets named by the manifest and the persisted dynamic rules.
    pub fn load(dir: &Path, manifest: &Value, dynamic_path: PathBuf) -> ExtDnr {
        let mut enabled = Vec::new();
        let mut rules = Vec::new();
        let resources = manifest
            .get("declarative_net_request")
            .and_then(|d| d.get("rule_resources"))
            .and_then(Value::as_array);
        for res in resources.into_iter().flatten() {
            let (Some(id), Some(path)) = (
                res.get("id").and_then(Value::as_str),
                res.get("path").and_then(Value::as_str),
            ) else {
                log::warn!("declarative_net_request rule_resources entry without id/path");
                continue;
            };
            if !res.get("enabled").and_then(Value::as_bool).unwrap_or(false) {
                continue;
            }
            let loaded = util::resolve_in(dir, path)
                .ok_or_else(|| "path not found in extension".to_string())
                .and_then(|p| fs::read_to_string(p).map_err(|e| e.to_string()))
                .and_then(|t| {
                    serde_json::from_str::<Value>(t.strip_prefix('\u{feff}').unwrap_or(&t))
                        .map_err(|e| e.to_string())
                });
            match loaded {
                Ok(Value::Array(raw)) => {
                    rules.extend(compile_all(&raw, id));
                    enabled.push(id.to_string());
                }
                Ok(_) => log::warn!("ruleset {id}: not a JSON array"),
                Err(e) => log::warn!("ruleset {id}: {e}"),
            }
        }
        let dynamic_raw: Vec<Value> = fs::read_to_string(&dynamic_path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let dynamic = RuleSet::new(compile_all(&dynamic_raw, "dynamic rules"));
        ExtDnr {
            enabled_rulesets: enabled,
            static_set: RuleSet::new(rules),
            dynamic_raw,
            dynamic,
            dynamic_path,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.static_set.is_empty() && self.dynamic.is_empty()
    }

    pub fn dynamic_rules(&self) -> &[Value] {
        &self.dynamic_raw
    }

    /// Removes `remove` ids, then adds `add`; all or nothing. Persists on success.
    pub fn update_dynamic(&mut self, add: &[Value], remove: &[u64]) -> Result<(), String> {
        let mut raw: Vec<Value> = self
            .dynamic_raw
            .iter()
            .filter(|r| !rule_id(r).is_some_and(|id| remove.contains(&id)))
            .cloned()
            .collect();
        for r in add {
            let id = rule_id(r).ok_or("Rule id must be a positive integer")?;
            if raw.iter().any(|x| rule_id(x) == Some(id)) {
                return Err(format!("Rule with id {id} does not have a unique ID."));
            }
            parse_rule(r)?;
            raw.push(r.clone());
        }
        if raw.len() > MAX_DYNAMIC_RULES {
            return Err("Dynamic rule count exceeded".into());
        }
        if raw.iter().filter(|r| is_regex_rule(r)).count() > MAX_REGEX_RULES {
            return Err("Dynamic regex rule count exceeded".into());
        }
        let data = serde_json::to_vec(&raw).map_err(|e| e.to_string())?;
        util::write_atomic(&self.dynamic_path, &data).map_err(|e| e.to_string())?;
        self.dynamic = RuleSet::new(compile_all(&raw, "dynamic rules"));
        self.dynamic_raw = raw;
        Ok(())
    }

    /// Deletes the persisted dynamic rules (uninstall).
    pub fn remove_files(&self) {
        let _ = fs::remove_file(&self.dynamic_path);
    }

    pub(crate) fn decide(&self, ctx: &Ctx, ext_id: &str) -> Decision {
        let a = self.static_set.best(ctx);
        let b = self.dynamic.best(ctx);
        let key = |r: &Rule| (r.priority, r.action.rank());
        let best = match (a, b) {
            (Some(x), Some(y)) => Some(if key(y) > key(x) { y } else { x }),
            (x, None) => x,
            (None, y) => y,
        };
        let Some(rule) = best else {
            return Decision::Pass;
        };
        match &rule.action {
            Action::Allow | Action::AllowAll => Decision::Pass,
            Action::Block => Decision::Block,
            Action::Upgrade => {
                upgrade(ctx.url).map_or(Decision::Pass, |u| Decision::Act(NetAction::Upgrade(u)))
            }
            Action::Redirect(r) => resolve_redirect(rule, r, ctx, ext_id)
                .map_or(Decision::Pass, |u| Decision::Act(NetAction::Redirect(u))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn url_matches(filter: &str, cs: bool, url: &str) -> bool {
        let rule = json!({"id": 1, "action": {"type": "block"},
            "condition": {"urlFilter": filter, "isUrlFilterCaseSensitive": cs, "resourceTypes": ["script"]}});
        let rule = parse_rule(&rule).unwrap().unwrap();
        let url = Url::parse(url).unwrap();
        let req = NetRequest {
            url: &url,
            initiator: None,
            kind: ResourceType::Script,
            method: "GET",
        };
        rule.cond.matches(&Ctx::new(&req))
    }

    #[test]
    fn url_filter_syntax() {
        assert!(url_matches(
            "||example.com^",
            false,
            "https://example.com/a"
        ));
        assert!(url_matches(
            "||example.com^",
            false,
            "https://sub.example.com:8080/a"
        ));
        assert!(!url_matches(
            "||example.com^",
            false,
            "https://notexample.com/a"
        ));
        assert!(!url_matches(
            "||example.com^",
            false,
            "https://example.com.evil.net/a"
        ));
        assert!(url_matches("||example.com^", false, "https://example.com"));
        assert!(url_matches(
            "|https://a.test/x",
            false,
            "https://a.test/x/y"
        ));
        assert!(!url_matches("|https://a.test/x", false, "http://a.test/x"));
        assert!(url_matches(
            "/ads/*.js|",
            false,
            "https://a.test/ads/b/c.js"
        ));
        assert!(!url_matches(
            "/ads/*.js|",
            false,
            "https://a.test/ads/b/c.js?x"
        ));
        assert!(url_matches("banner", false, "https://a.test/BANNER.png"));
        assert!(!url_matches("banner", true, "https://a.test/BANNER.png"));
        assert!(url_matches("a^b", false, "https://x.test/a/b"));
        assert!(!url_matches("a^b", false, "https://x.test/a-b"));
        assert!(url_matches("track.js^", false, "https://x.test/track.js"));
    }

    #[test]
    fn registrable_domains() {
        assert_eq!(registrable("a.b.example.com"), "example.com");
        assert_eq!(registrable("a.example.co.uk"), "example.co.uk");
        assert_eq!(registrable("example.com"), "example.com");
        assert_eq!(registrable("127.0.0.1"), "127.0.0.1");
    }

    #[test]
    fn invalid_rules() {
        let bad = [
            json!({"id": 0, "action": {"type": "block"}}),
            json!({"id": 1, "action": {"type": "nope"}}),
            json!({"id": 1, "action": {"type": "block"}, "condition": {"urlFilter": "a", "regexFilter": "b"}}),
            json!({"id": 1, "action": {"type": "redirect"}}),
            json!({"id": 1, "action": {"type": "redirect", "redirect": {"regexSubstitution": "x"}}}),
            json!({"id": 1, "action": {"type": "block"}, "condition": {"resourceTypes": ["bogus"]}}),
        ];
        for b in bad {
            assert!(parse_rule(&b).is_err(), "{b}");
        }
        let skipped = json!({"id": 1, "action": {"type": "modifyHeaders"}});
        assert!(parse_rule(&skipped).unwrap().is_none());
    }

    #[test]
    fn redirects_only_to_allowed_schemes() {
        let refused = [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "blob:https://a.test/x",
            "about:blank",
            "view-source:https://a.test/",
        ];
        for target in refused {
            let rule = json!({"id": 1, "action": {"type": "redirect", "redirect": {"url": target}}});
            assert!(parse_rule(&rule).is_err(), "{target} must be refused");
        }
        let allowed = [
            "https://a.test/",
            "http://a.test/",
            "data:text/plain,x",
            "chrome-extension://abc/x.js",
        ];
        for target in allowed {
            let rule = json!({"id": 1, "action": {"type": "redirect", "redirect": {"url": target}}});
            assert!(parse_rule(&rule).unwrap().is_some(), "{target} must be accepted");
        }
    }

    fn regex_rules(count: usize) -> Vec<Value> {
        (1..=count as u64)
            .map(|id| {
                json!({"id": id, "action": {"type": "block"},
                       "condition": {"regexFilter": "^https://a\\.test/"}})
            })
            .collect()
    }

    #[test]
    fn static_regex_rules_are_capped() {
        let compiled = compile_all(&regex_rules(MAX_REGEX_RULES + 5), "test");
        assert_eq!(compiled.len(), MAX_REGEX_RULES);

        // Rules without a regexFilter are not counted against the cap.
        let mut raw = regex_rules(MAX_REGEX_RULES);
        raw.push(json!({"id": 5000, "action": {"type": "block"}, "condition": {"urlFilter": "x"}}));
        assert_eq!(compile_all(&raw, "test").len(), MAX_REGEX_RULES + 1);
    }

    #[test]
    fn dynamic_regex_rules_are_capped() {
        let mut dnr = ExtDnr::default();
        let err = dnr
            .update_dynamic(&regex_rules(MAX_REGEX_RULES + 1), &[])
            .unwrap_err();
        assert!(err.contains("regex rule count"), "{err}");
        assert!(dnr.dynamic_rules().is_empty(), "a refused update changes nothing");
    }
}
