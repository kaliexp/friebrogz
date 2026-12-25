//! Hidden WebViews that run extension background pages (service workers, event pages and MV2
//! background pages). The extension manager decides when one starts and stops
//! (`Net::background_commands`); this only owns the WebViews.
//!
//! A background WebView has its own tiny offscreen rendering context, is never shown and is
//! never painted. Dropping it ends the page and frees its memory.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use dpi::PhysicalSize;
use servo::{OffscreenRenderingContext, WebView, WebViewBuilder, WebViewId};
use url::Url;

use crate::shell::Shell;

struct BgView {
    webview: WebView,
    /// Kept for as long as the WebView lives.
    _context: Rc<OffscreenRenderingContext>,
}

#[derive(Default)]
pub struct BackgroundHost {
    views: RefCell<HashMap<String, BgView>>,
}

impl BackgroundHost {
    /// Creates the background WebView of `ext_id` on `url`. A running one is replaced.
    pub fn start(&self, shell: &Shell, ext_id: &str, url: Url) {
        self.stop(ext_id);
        let context = Rc::new(shell.window_context.offscreen_context(PhysicalSize::new(1, 1)));
        let webview = WebViewBuilder::new(&shell.servo, context.clone())
            .url(url)
            .hidpi_scale_factor(shell.hidpi())
            .delegate(shell.delegate.clone())
            .user_content_manager(shell.net.background_content(&shell.servo, ext_id))
            .build();
        log::info!("background of {ext_id} started ({} running)", self.views.borrow().len() + 1);
        self.views.borrow_mut().insert(ext_id.to_owned(), BgView { webview, _context: context });
    }

    /// Drops the WebView. Returns whether there was one.
    pub fn stop(&self, ext_id: &str) -> bool {
        let removed = self.views.borrow_mut().remove(ext_id);
        if removed.is_some() {
            log::info!("background of {ext_id} stopped ({} running)", self.views.borrow().len());
        }
        removed.is_some()
    }

    /// The extension whose background page this WebView shows.
    pub fn ext_of(&self, id: WebViewId) -> Option<String> {
        self.views
            .borrow()
            .iter()
            .find(|(_, v)| v.webview.id() == id)
            .map(|(ext, _)| ext.clone())
    }

    /// Drops every WebView (shutdown).
    pub fn clear(&self) {
        self.views.borrow_mut().clear();
    }
}
