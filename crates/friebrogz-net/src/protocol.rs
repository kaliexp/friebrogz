//! `chrome-extension://<id>/<path>` served from the extension manager.

use std::collections::HashMap;
use std::hash::Hash;
use std::pin::Pin;
use std::sync::{Arc, LazyLock, Mutex};

use content_security_policy::Destination;
use friebrogz_ext::ExtensionManager;
use http::HeaderValue;
use http::header::{ACCESS_CONTROL_ALLOW_ORIGIN, CONTENT_TYPE};
use net_traits::request::Origin;
use servo::WebViewId;
use servo::protocol_handler::{
    DoneChannel, FetchContext, NetworkError, ProtocolHandler, Request, ResourceFetchTiming,
    Response, ResponseBody,
};
use url::Url;

use crate::lock;

/// WebViews tracked at once; the table is cleared when it fills up.
const MAX_TRACKED_VIEWS: usize = 64;

/// Stands in for an opaque origin that is not a known extension page. Nothing matches it, so
/// only the extension's own files are refused to it and `web_accessible_resources` entries
/// that match every origin are allowed.
static UNKNOWN_ORIGIN: LazyLock<Url> =
    LazyLock::new(|| Url::parse("null://opaque/").expect("literal URL"));

/// Which extension each WebView is showing. A WebView is entered when its top-level document is
/// loaded by the browser (the popup, or a typed `chrome-extension://` URL) and left when a
/// page-initiated document load reaches this handler. Navigations to web pages never reach it,
/// so an entry can outlive the extension page; web origins are checked before the table, so
/// only opaque-origin content in that WebView is affected.
struct ExtensionPages<K> {
    by_view: HashMap<K, String>,
}

impl<K: Hash + Eq> ExtensionPages<K> {
    fn new() -> Self {
        ExtensionPages { by_view: HashMap::new() }
    }

    fn set(&mut self, view: K, ext_id: &str) {
        if self.by_view.len() >= MAX_TRACKED_VIEWS && !self.by_view.contains_key(&view) {
            self.by_view.clear();
        }
        self.by_view.insert(view, ext_id.to_owned());
    }

    fn forget(&mut self, view: &K) {
        self.by_view.remove(view);
    }

    fn get(&self, view: &K) -> Option<&str> {
        self.by_view.get(view).map(String::as_str)
    }
}

/// Who asked for a resource.
#[derive(Debug, PartialEq)]
enum Initiator {
    /// A browser-initiated top-level load: no restriction.
    Browser,
    /// A page; the extension decides from this URL what it may read.
    Page(Url),
}

impl Initiator {
    fn url(&self) -> Option<&Url> {
        match self {
            Initiator::Browser => None,
            Initiator::Page(url) => Some(url),
        }
    }
}

/// Resolves the initiator from what a request carries:
/// 1. The referrer, when Servo kept one.
/// 2. A web origin (`https://site/`).
/// 3. A document request with neither is a navigation by the browser.
/// 4. An opaque origin. Extension pages have one (`chrome-extension` is not a tuple-origin
///    scheme) and Servo often drops their referrer, so the WebView decides: one known to show
///    extension `page_ext` is that extension's own page.
/// 5. Otherwise an unknown opaque origin.
fn resolve_initiator(
    referrer: Option<&Url>,
    web_origin: Option<Url>,
    is_document: bool,
    page_ext: Option<&str>,
) -> Initiator {
    if let Some(referrer) = referrer {
        return Initiator::Page(referrer.clone());
    }
    if let Some(origin) = web_origin {
        return Initiator::Page(origin);
    }
    if is_document {
        return Initiator::Browser;
    }
    let own_page = page_ext.and_then(|id| Url::parse(&format!("chrome-extension://{id}/")).ok());
    Initiator::Page(own_page.unwrap_or_else(|| UNKNOWN_ORIGIN.clone()))
}

/// The request's origin when it is a web origin; opaque and unresolved origins give `None`.
fn web_origin(request: &Request) -> Option<Url> {
    let origin = match (&request.origin, &request.client) {
        (Origin::Origin(_), _) => &request.origin,
        (Origin::Client, Some(client)) => &client.origin,
        (Origin::Client, None) => return None,
    };
    let Origin::Origin(origin) = origin else {
        return None;
    };
    let serialized = origin.ascii_serialization();
    if serialized == "null" {
        return None;
    }
    Url::parse(&format!("{serialized}/")).ok()
}

pub struct ExtensionProtocol {
    ext: Arc<Mutex<ExtensionManager>>,
    pages: Mutex<ExtensionPages<WebViewId>>,
}

impl ExtensionProtocol {
    pub fn new(ext: Arc<Mutex<ExtensionManager>>) -> ExtensionProtocol {
        ExtensionProtocol {
            ext,
            pages: Mutex::new(ExtensionPages::new()),
        }
    }

    fn serve(&self, request: &Request) -> Option<(Vec<u8>, String)> {
        let url = request.current_url();
        let id = url.host_str()?;
        let view = request.target_webview_id;
        let is_document = request.destination == Destination::Document;
        let page_ext = view.and_then(|v| lock(&self.pages).get(&v).map(str::to_owned));
        let initiator = resolve_initiator(
            request.referrer.to_url().map(|u| u.as_url()),
            web_origin(request),
            is_document,
            page_ext.as_deref(),
        );
        let found = lock(&self.ext).resource(id, url.path(), initiator.url());
        match (&initiator, view) {
            (Initiator::Browser, Some(view)) if found.is_some() => lock(&self.pages).set(view, id),
            (Initiator::Page(_), Some(view)) if is_document => lock(&self.pages).forget(&view),
            _ => {},
        }
        if found.is_none() {
            log::warn!(
                "chrome-extension request refused: {url} destination={:?} referrer={:?} origin={:?} webview={view:?}",
                request.destination,
                request.referrer,
                request.origin,
            );
        }
        found
    }
}

impl ProtocolHandler for ExtensionProtocol {
    fn is_fetchable(&self) -> bool {
        true
    }

    fn is_secure(&self) -> bool {
        true
    }

    fn load<'a>(
        &'a self,
        request: &'a mut Request,
        _done_chan: &mut DoneChannel,
        _context: &FetchContext,
    ) -> Pin<Box<dyn Future<Output = Response> + Send + 'a>> {
        let response = match self.serve(request) {
            Some((bytes, mime)) => {
                let mut response = Response::new(
                    request.current_url(),
                    ResourceFetchTiming::new(request.timing_type()),
                );
                response.headers.insert(
                    CONTENT_TYPE,
                    HeaderValue::from_str(&mime)
                        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
                );
                response
                    .headers
                    .insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
                *response.body.lock() = ResponseBody::Done(bytes);
                response
            },
            None => Response::network_error(NetworkError::ResourceLoadError(
                "extension resource not found".to_owned(),
            )),
        };
        Box::pin(std::future::ready(response))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn initiator_priority() {
        let referrer = url("chrome-extension://abc/popup.html");
        let web = url("https://site.test/");
        // A referrer beats everything.
        assert_eq!(
            resolve_initiator(Some(&referrer), Some(web.clone()), true, Some("other")),
            Initiator::Page(referrer)
        );
        // Then a web origin, even for a WebView known to show an extension page.
        assert_eq!(
            resolve_initiator(None, Some(web.clone()), false, Some("abc")),
            Initiator::Page(web)
        );
        // A bare document load is the browser navigating.
        assert_eq!(resolve_initiator(None, None, true, None), Initiator::Browser);
        // An opaque-origin subresource from a known extension page is that extension's page.
        assert_eq!(
            resolve_initiator(None, None, false, Some("abc")),
            Initiator::Page(url("chrome-extension://abc/"))
        );
        // Unknown opaque origins get the placeholder.
        assert_eq!(
            resolve_initiator(None, None, false, None),
            Initiator::Page(url("null://opaque/"))
        );
    }

    #[test]
    fn page_table_tracks_and_bounds() {
        let mut pages = ExtensionPages::new();
        pages.set(1u32, "a");
        pages.set(2u32, "b");
        assert_eq!(pages.get(&1), Some("a"));
        pages.set(1, "c");
        assert_eq!(pages.get(&1), Some("c"));
        pages.forget(&1);
        assert_eq!(pages.get(&1), None);
        assert_eq!(pages.get(&2), Some("b"));
        for view in 10..10 + MAX_TRACKED_VIEWS as u32 + 5 {
            pages.set(view, "x");
        }
        assert!(pages.by_view.len() <= MAX_TRACKED_VIEWS);
        assert_eq!(pages.get(&(10 + MAX_TRACKED_VIEWS as u32 + 4)), Some("x"));
    }

    /// An extension page's own script, stylesheet and image load; other origins do not.
    #[test]
    fn extension_page_subresources_are_served() {
        let dir = tempfile::tempdir().unwrap();
        let ext_dir = dir.path().join("ext");
        fs::create_dir_all(&ext_dir).unwrap();
        fs::write(
            ext_dir.join("manifest.json"),
            r#"{"manifest_version":3,"name":"Test","version":"1.0","action":{"default_popup":"popup.html"}}"#,
        )
        .unwrap();
        fs::write(ext_dir.join("popup.html"), "<script src=popup.js></script>").unwrap();
        fs::write(ext_dir.join("popup.js"), "1").unwrap();
        let mut manager = ExtensionManager::load(&dir.path().join("installed"), &dir.path().join("storage"));
        let id = manager.install_unpacked(&ext_dir).unwrap();

        let browser = resolve_initiator(None, None, true, None);
        assert!(manager.resource(&id, "/popup.html", browser.url()).is_some());

        let own_page = resolve_initiator(None, None, false, Some(&id));
        let (body, mime) = manager.resource(&id, "/popup.js", own_page.url()).expect("own subresource");
        assert_eq!(body, b"1");
        assert!(mime.contains("javascript"), "{mime}");

        let unknown = resolve_initiator(None, None, false, None);
        assert!(manager.resource(&id, "/popup.js", unknown.url()).is_none());
        let web = resolve_initiator(None, Some(url("https://evil.test/")), false, Some(&id));
        assert!(manager.resource(&id, "/popup.js", web.url()).is_none());
        let other = resolve_initiator(None, None, false, Some("someotherextensionid"));
        assert!(manager.resource(&id, "/popup.js", other.url()).is_none());
    }
}
