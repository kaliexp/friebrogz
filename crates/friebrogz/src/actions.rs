//! Routing of the intents the chrome emits (`friebrogz_ui::Action`).

use std::path::PathBuf;

use friebrogz_core::settings::Settings;
use friebrogz_core::url_input;
use friebrogz_ui::{Action, Lang};
use url::Url;

use crate::shell::{Shell, now_unix};

const SUGGESTIONS: usize = 8;

fn tr(lang: Lang, en: &'static str, ru: &'static str) -> &'static str {
    match lang {
        Lang::En => en,
        Lang::Ru => ru,
    }
}

/// Settings that Servo reads only when it starts.
fn needs_restart(old: &Settings, new: &Settings) -> bool {
    old.process_mode != new.process_mode || old.javascript_jit != new.javascript_jit || old.language != new.language
}

/// The host a site exception is keyed by.
fn host_of(url: &str) -> Option<String> {
    Url::parse(url).ok()?.host_str().map(str::to_owned)
}

fn show_error(lang: Lang, message: &str) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(tr(lang, "Extension", "Расширение"))
        .set_description(message)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

impl Shell {
    /// Applies one action from the chrome. Window actions (drag, maximize) are the app's.
    pub fn handle_action(&self, action: Action) {
        let handled = self.tabs.borrow_mut().handle(self, &action);
        if handled {
            self.after_tab_change();
            return;
        }
        match action {
            Action::Navigate(text) => self.navigate_text(&text),
            Action::OpenUrl(text) => match Url::parse(&text) {
                Ok(url) => self.navigate(url),
                Err(_) => self.navigate_text(&text),
            },
            Action::QueryChanged(query) => {
                let found = self.history.borrow().suggest(&query, SUGGESTIONS, now_unix());
                *self.suggestions.borrow_mut() = found;
            },
            Action::ToggleCompactMode => {
                {
                    let mut settings = self.settings.borrow_mut();
                    settings.ui.compact_mode = !settings.ui.compact_mode;
                }
                self.save_settings();
            },
            Action::SidebarResized(width) => {
                self.settings.borrow_mut().ui.sidebar_width = width.clamp(180.0, 420.0);
                self.save_settings();
            },
            Action::FocusContent => self.focus_content(),
            Action::ToggleSiteAdblock => self.toggle_site_adblock(),
            Action::UpdateFilterLists => {
                self.net.update_filter_lists(&self.settings.borrow());
                self.mark_views_stale();
            },
            Action::OpenExtensionPopup { id, anchor } => self.open_popup(id, anchor),
            Action::InstallExtensionFile => {
                let picked = rfd::FileDialog::new()
                    .set_title(tr(self.lang(), "Install extension", "Установить расширение"))
                    .add_filter("Extension", &["crx", "xpi", "zip"])
                    .pick_file();
                if let Some(path) = picked {
                    self.install(path, false);
                }
            },
            Action::InstallUnpackedExtension => {
                let picked = rfd::FileDialog::new()
                    .set_title(tr(self.lang(), "Load unpacked extension", "Загрузить распакованное расширение"))
                    .pick_folder();
                if let Some(dir) = picked {
                    self.install(dir, true);
                }
            },
            Action::SetExtensionEnabled(id, enabled) => {
                let result = self.net.set_extension_enabled(&id, enabled);
                self.extension_result(result.map(|()| id));
            },
            Action::RemoveExtension(id) => {
                let result = self.net.remove_extension(&id);
                self.extension_result(result.map(|()| id));
            },
            Action::UpdateSettings(settings) => self.update_settings(settings),
            Action::ClearHistory => self.clear_history(),
            // Window moves belong to the app; every other variant is a tab, workspace or page
            // action that `Tabs::handle` already took.
            _ => {},
        }
        self.request_redraw();
    }

    fn navigate_text(&self, text: &str) {
        let template = self.settings.borrow().search_template();
        if let Some(url) = url_input::resolve(text, template) {
            self.navigate(url);
        }
    }

    fn toggle_site_adblock(&self) {
        let host = {
            let tabs = self.tabs.borrow();
            tabs.active_tab().and_then(|id| tabs.tab_url(id)).and_then(|url| host_of(&url))
        };
        let Some(host) = host else { return };
        {
            let mut settings = self.settings.borrow_mut();
            let exceptions = &mut settings.adblock.site_exceptions;
            match exceptions.iter().position(|h| *h == host) {
                Some(at) => {
                    exceptions.remove(at);
                },
                None => exceptions.push(host),
            }
        }
        self.save_settings();
        self.net.apply_settings(&self.settings.borrow());
        self.mark_views_stale();
        self.handle_action(Action::Reload);
    }

    fn update_settings(&self, new: Settings) {
        let restart = needs_restart(&self.settings.borrow(), &new);
        *self.settings.borrow_mut() = new;
        self.save_settings();
        self.net.apply_settings(&self.settings.borrow());
        self.refresh_theme();
        self.mark_views_stale();
        if restart {
            log::info!("settings saved; process mode, JIT and language apply after a restart");
        }
    }

    fn install(&self, path: PathBuf, unpacked: bool) {
        let result = if unpacked { self.net.install_unpacked(&path) } else { self.net.install_file(&path) };
        self.extension_result(result);
    }

    fn extension_result(&self, result: Result<String, String>) {
        match result {
            Ok(id) => log::info!("extension {id} updated"),
            Err(err) => {
                log::warn!("extension operation failed: {err}");
                show_error(self.lang(), &err);
            },
        }
        self.mark_views_stale();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use friebrogz_core::settings::ProcessMode;

    #[test]
    fn only_engine_startup_settings_need_a_restart() {
        let old = Settings::default();
        let mut new = old.clone();
        new.ui.compact_mode = true;
        new.adblock.enabled = false;
        new.memory.max_live_tabs = 2;
        assert!(!needs_restart(&old, &new));
        new.process_mode = ProcessMode::Single;
        assert!(needs_restart(&old, &new));
        let mut jit = old.clone();
        jit.javascript_jit = !old.javascript_jit;
        assert!(needs_restart(&old, &jit));
    }

    #[test]
    fn exceptions_are_keyed_by_host() {
        assert_eq!(host_of("https://news.example.com:8443/a?b=1").as_deref(), Some("news.example.com"));
        assert_eq!(host_of("about:blank"), None);
        assert_eq!(host_of(""), None);
    }
}
