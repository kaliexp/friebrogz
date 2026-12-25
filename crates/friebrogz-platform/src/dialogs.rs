/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Embedder dialogs (alert/confirm/prompt, authentication, permissions, pickers, context menu).
//! Ported from servoshell `desktop/dialog.rs`, restyled with `friebrogz_ui::theme` and translated
//! for `friebrogz_ui::Lang`. Dialogs live in one stack per WebView; only the active WebView's top
//! dialog is drawn, always inside the page content rectangle.

use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

use egui::{Align, Align2, Area, Button, Id, Layout, Order, Pos2, Rect, RichText, ScrollArea, Ui, vec2};
use friebrogz_ui::Lang;
use friebrogz_ui::theme::{self, Palette};
use rfd::AsyncFileDialog;
use servo::{
    AlertDialog, AuthenticationRequest, BluetoothDeviceSelectionRequest, ColorPicker, ConfirmDialog,
    ContextMenu, ContextMenuAction, ContextMenuItem, DeviceIntRect, EmbedderControl, EmbedderControlId,
    FilePicker, PermissionFeature, PermissionRequest, PromptDialog, RgbColor, SelectElement,
    SelectElementOption, SelectElementOptionOrOptgroup, SimpleDialog, WebViewId,
};
use url::Url;
use winit::window::Window;

const MIN_WIDTH: f32 = 150.0;
const CARD_MAX_WIDTH: f32 = 420.0;
const CARD_MIN_WIDTH: f32 = 280.0;
const CARD_MARGIN: f32 = 16.0;

/// Context-menu actions that need the browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogRequest {
    OpenInNewTab(Url),
}

fn tr(lang: Lang, en: &'static str, ru: &'static str) -> &'static str {
    match lang {
        Lang::En => en,
        Lang::Ru => ru,
    }
}

/// Host (and port) of a page URL as shown in dialogs; the whole URL when it has no host.
pub fn display_origin(url: &Url) -> String {
    match (url.host_str(), url.port()) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (Some(host), None) => host.to_owned(),
        _ => url.as_str().to_owned(),
    }
}

/// What a permission request is for, in the form "wants to access <this>".
fn feature_phrase(lang: Lang, feature: PermissionFeature) -> &'static str {
    use PermissionFeature as F;
    match feature {
        F::Geolocation => tr(lang, "your location", "вашему местоположению"),
        F::Notifications => tr(lang, "notifications", "уведомлениям"),
        F::Push => tr(lang, "push notifications", "push-уведомлениям"),
        F::Midi => tr(lang, "MIDI devices", "MIDI-устройствам"),
        F::Camera => tr(lang, "your camera", "вашей камере"),
        F::Microphone => tr(lang, "your microphone", "вашему микрофону"),
        F::Speaker => tr(lang, "your speakers", "вашим динамикам"),
        F::DeviceInfo => tr(lang, "your device information", "информации о вашем устройстве"),
        F::BackgroundSync => tr(lang, "background sync", "фоновой синхронизации"),
        F::Bluetooth => tr(lang, "Bluetooth devices", "устройствам Bluetooth"),
        F::PersistentStorage => tr(lang, "persistent storage", "постоянному хранилищу"),
        F::ScreenWakeLock(_) => tr(lang, "the screen wake lock", "блокировке отключения экрана"),
        F::Gamepad => tr(lang, "your gamepads", "вашим геймпадам"),
    }
}

fn permission_message(lang: Lang, origin: &str, feature: PermissionFeature) -> String {
    let who = if origin.is_empty() { tr(lang, "This page", "Эта страница") } else { origin };
    match lang {
        Lang::En => format!("{who} wants to access {}.", feature_phrase(lang, feature)),
        Lang::Ru => format!("{who} запрашивает доступ к {}.", feature_phrase(lang, feature)),
    }
}

fn action_label(lang: Lang, action: ContextMenuAction, servo_label: &str) -> String {
    if lang == Lang::En {
        return servo_label.to_owned();
    }
    use ContextMenuAction as A;
    match action {
        A::GoBack => "Назад",
        A::GoForward => "Вперёд",
        A::Reload => "Обновить",
        A::CopyLink => "Копировать ссылку",
        A::OpenLinkInNewWebView => "Открыть ссылку в новой вкладке",
        A::CopyImageLink => "Копировать ссылку на изображение",
        A::OpenImageInNewView => "Открыть изображение в новой вкладке",
        A::Cut => "Вырезать",
        A::Copy => "Копировать",
        A::Paste => "Вставить",
        A::SelectAll => "Выделить всё",
    }
    .to_owned()
}

/// Wakes the UI event loop when the native file dialog completes.
struct FnWaker(Box<dyn Fn() + Send + Sync>);

impl Wake for FnWaker {
    fn wake(self: Arc<Self>) {
        (self.0)();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        (self.0)();
    }
}

type FileFuture = Pin<Box<dyn Future<Output = Option<Vec<PathBuf>>>>>;

enum Dialog {
    File { future: FileFuture, waker: Waker, picker: Option<FilePicker> },
    Alert(Option<AlertDialog>),
    Confirm(Option<ConfirmDialog>),
    Prompt(Option<PromptDialog>),
    Authentication { username: String, password: String, request: Option<AuthenticationRequest> },
    Permission { feature: PermissionFeature, request: Option<PermissionRequest> },
    SelectDevice { request: Option<BluetoothDeviceSelectionRequest>, selected: usize },
    SelectElement(Option<SelectElement>),
    ColorPicker { color: egui::Color32, picker: Option<ColorPicker> },
    ContextMenu(Option<ContextMenu>),
}

/// Result of a button row.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    None,
    Primary,
    Secondary,
}

fn escape(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.key_pressed(egui::Key::Escape))
}

fn enter(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.key_pressed(egui::Key::Enter))
}

/// Centered glass card inside `content_rect`.
fn card<R>(
    ctx: &egui::Context,
    id: &str,
    content_rect: Rect,
    p: &Palette,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let max = (content_rect.width() - 2.0 * CARD_MARGIN).clamp(120.0, CARD_MAX_WIDTH);
    Area::new(Id::new(("friebrogz-dialog", id)))
        .order(Order::Foreground)
        .pivot(Align2::CENTER_CENTER)
        .fixed_pos(content_rect.center())
        .constrain_to(content_rect)
        .show(ctx, |ui| {
            theme::panel_frame(p)
                .show(ui, |ui| {
                    ui.set_max_width(max);
                    ui.set_min_width(max.min(CARD_MIN_WIDTH));
                    add(ui)
                })
                .inner
        })
        .inner
}

/// "<origin> says" banner that marks a dialog as page content.
fn origin_header(ui: &mut Ui, p: &Palette, lang: Lang, origin: &str) {
    let text = if origin.is_empty() {
        tr(lang, "This page says", "Эта страница сообщает").to_owned()
    } else {
        match lang {
            Lang::En => format!("{origin} says"),
            Lang::Ru => format!("{origin} сообщает"),
        }
    };
    ui.label(RichText::new(text).strong().color(p.ember));
    ui.separator();
}

fn message_body(ui: &mut Ui, message: &str) {
    ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
        ui.label(message);
    });
    ui.add_space(8.0);
}

fn buttons(ui: &mut Ui, primary: &str, secondary: Option<&str>) -> Choice {
    let mut choice = Choice::None;
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if theme::fryer_button(ui, primary).clicked() {
            choice = Choice::Primary;
        }
        if let Some(secondary) = secondary
            && ui.button(secondary).clicked()
        {
            choice = Choice::Secondary;
        }
    });
    choice
}

fn to_content_rect(ctx: &egui::Context, content_rect: Rect, rect: DeviceIntRect) -> Rect {
    let rect = rect.to_f32() / ctx.pixels_per_point();
    Rect::from_min_max(Pos2::new(rect.min.x, rect.min.y), Pos2::new(rect.max.x, rect.max.y))
        .translate(content_rect.min.to_vec2())
}

/// Popup anchored below an element of the page.
fn popup<R>(
    ctx: &egui::Context,
    id: &str,
    anchor: Pos2,
    content_rect: Rect,
    p: &Palette,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    let shown = Area::new(Id::new(("friebrogz-popup", id)))
        .order(Order::Foreground)
        .fixed_pos(anchor)
        .constrain_to(content_rect)
        .show(ctx, |ui| {
            theme::panel_frame(p)
                .show(ui, |ui| {
                    ui.set_min_width(MIN_WIDTH);
                    add(ui)
                })
                .inner
        });
    egui::InnerResponse::new(shown.inner, shown.response)
}

struct Ctx<'a> {
    ctx: &'a egui::Context,
    lang: Lang,
    content_rect: Rect,
    p: Palette,
    origin: &'a str,
    requests: &'a mut Vec<DialogRequest>,
}

impl Dialog {
    fn file(picker: FilePicker, window: &Window, wake: Box<dyn Fn() + Send + Sync>) -> Dialog {
        let mut dialog = AsyncFileDialog::new().set_parent(window);
        if !picker.filter_patterns().is_empty() {
            let filters: Vec<_> = picker.filter_patterns().iter().map(|pattern| pattern.0.clone()).collect();
            dialog = dialog.add_filter("*", &filters);
        }
        // `pick_*` must be called here (not inside the async block) so the dialog opens at once.
        let future: FileFuture = if picker.select_directory() {
            let pending = dialog.pick_folder();
            Box::pin(async move { pending.await.map(|h| vec![h.path().to_owned()]) })
        } else if picker.allow_select_multiple() {
            let pending = dialog.pick_files();
            Box::pin(async move { pending.await.map(|hs| hs.iter().map(|h| h.path().to_owned()).collect()) })
        } else {
            let pending = dialog.pick_file();
            Box::pin(async move { pending.await.map(|h| vec![h.path().to_owned()]) })
        };
        Dialog::File { future, waker: Waker::from(Arc::new(FnWaker(wake))), picker: Some(picker) }
    }

    /// Returns false once the dialog is finished.
    fn update(&mut self, c: &mut Ctx) -> bool {
        match self {
            Dialog::File { future, waker, picker } => {
                let Some(file_picker) = picker.as_mut() else { return false };
                match future.as_mut().poll(&mut Context::from_waker(waker)) {
                    Poll::Ready(Some(paths)) => {
                        file_picker.select(&paths);
                        if let Some(picker) = picker.take() {
                            picker.submit();
                        }
                        false
                    }
                    Poll::Ready(None) => {
                        if let Some(picker) = picker.take() {
                            picker.dismiss();
                        }
                        false
                    }
                    Poll::Pending => true,
                }
            }
            Dialog::Alert(alert) => {
                let Some(dialog) = alert.as_ref() else { return false };
                let mut done = false;
                card(c.ctx, "alert", c.content_rect, &c.p, |ui| {
                    origin_header(ui, &c.p, c.lang, c.origin);
                    message_body(ui, dialog.message());
                    done = buttons(ui, tr(c.lang, "OK", "ОК"), None) == Choice::Primary;
                });
                done |= escape(c.ctx) || enter(c.ctx);
                if done {
                    if let Some(dialog) = alert.take() {
                        dialog.confirm();
                    }
                    return false;
                }
                true
            }
            Dialog::Confirm(confirm) => {
                let Some(dialog) = confirm.as_ref() else { return false };
                let mut choice = Choice::None;
                card(c.ctx, "confirm", c.content_rect, &c.p, |ui| {
                    origin_header(ui, &c.p, c.lang, c.origin);
                    message_body(ui, dialog.message());
                    choice = buttons(ui, tr(c.lang, "OK", "ОК"), Some(tr(c.lang, "Cancel", "Отмена")));
                });
                if enter(c.ctx) {
                    choice = Choice::Primary;
                } else if escape(c.ctx) {
                    choice = Choice::Secondary;
                }
                match choice {
                    Choice::None => true,
                    Choice::Primary => {
                        if let Some(dialog) = confirm.take() {
                            dialog.confirm();
                        }
                        false
                    }
                    Choice::Secondary => {
                        if let Some(dialog) = confirm.take() {
                            dialog.dismiss();
                        }
                        false
                    }
                }
            }
            Dialog::Prompt(prompt) => {
                let Some(dialog) = prompt.as_mut() else { return false };
                let mut choice = Choice::None;
                let mut text = dialog.current_value().to_owned();
                card(c.ctx, "prompt", c.content_rect, &c.p, |ui| {
                    origin_header(ui, &c.p, c.lang, c.origin);
                    message_body(ui, dialog.message());
                    ui.add(egui::TextEdit::singleline(&mut text).desired_width(f32::INFINITY));
                    ui.add_space(8.0);
                    choice = buttons(ui, tr(c.lang, "OK", "ОК"), Some(tr(c.lang, "Cancel", "Отмена")));
                });
                dialog.set_current_value(&text);
                if enter(c.ctx) {
                    choice = Choice::Primary;
                } else if escape(c.ctx) {
                    choice = Choice::Secondary;
                }
                match choice {
                    Choice::None => true,
                    Choice::Primary => {
                        if let Some(dialog) = prompt.take() {
                            dialog.confirm();
                        }
                        false
                    }
                    Choice::Secondary => {
                        if let Some(dialog) = prompt.take() {
                            dialog.dismiss();
                        }
                        false
                    }
                }
            }
            Dialog::Authentication { username, password, request } => {
                let Some(req) = request.as_ref() else { return false };
                let site = display_origin(req.url());
                let mut choice = Choice::None;
                card(c.ctx, "auth", c.content_rect, &c.p, |ui| {
                    ui.label(RichText::new(&site).strong().color(c.p.ember));
                    ui.separator();
                    ui.label(tr(c.lang, "This site is asking you to sign in.", "Этот сайт запрашивает вход."));
                    ui.add_space(8.0);
                    ui.label(tr(c.lang, "Username", "Имя пользователя"));
                    ui.add(egui::TextEdit::singleline(username).desired_width(f32::INFINITY));
                    ui.add_space(6.0);
                    ui.label(tr(c.lang, "Password", "Пароль"));
                    ui.add(egui::TextEdit::singleline(password).password(true).desired_width(f32::INFINITY));
                    ui.add_space(8.0);
                    choice = buttons(ui, tr(c.lang, "Sign in", "Войти"), Some(tr(c.lang, "Cancel", "Отмена")));
                });
                if enter(c.ctx) {
                    choice = Choice::Primary;
                } else if escape(c.ctx) {
                    choice = Choice::Secondary;
                }
                match choice {
                    Choice::None => true,
                    Choice::Primary => {
                        if let Some(request) = request.take() {
                            request.authenticate(username.clone(), password.clone());
                        }
                        false
                    }
                    // Dropping the request answers "no credentials".
                    Choice::Secondary => false,
                }
            }
            Dialog::Permission { feature, request } => {
                if request.is_none() {
                    return false;
                }
                let message = permission_message(c.lang, c.origin, *feature);
                let mut choice = Choice::None;
                card(c.ctx, "permission", c.content_rect, &c.p, |ui| {
                    ui.label(message.as_str());
                    ui.add_space(8.0);
                    choice = buttons(ui, tr(c.lang, "Allow", "Разрешить"), Some(tr(c.lang, "Deny", "Запретить")));
                });
                if escape(c.ctx) {
                    choice = Choice::Secondary;
                }
                match choice {
                    Choice::None => true,
                    Choice::Primary => {
                        if let Some(request) = request.take() {
                            request.allow();
                        }
                        false
                    }
                    Choice::Secondary => {
                        if let Some(request) = request.take() {
                            request.deny();
                        }
                        false
                    }
                }
            }
            Dialog::SelectDevice { request, selected } => {
                let Some(req) = request.as_ref() else { return false };
                let has_choice = req.devices().get(*selected).is_some();
                let mut choice = Choice::None;
                card(c.ctx, "device", c.content_rect, &c.p, |ui| {
                    ui.label(RichText::new(tr(c.lang, "Choose a device", "Выберите устройство")).strong());
                    ui.add_space(6.0);
                    let current = req.devices().get(*selected).map(|d| d.name.clone()).unwrap_or_default();
                    egui::ComboBox::from_id_salt("friebrogz-device").selected_text(current).show_ui(ui, |ui| {
                        for (i, device) in req.devices().iter().enumerate() {
                            ui.selectable_value(selected, i, device.name.clone());
                        }
                    });
                    ui.add_space(8.0);
                    choice = buttons(ui, tr(c.lang, "OK", "ОК"), Some(tr(c.lang, "Cancel", "Отмена")));
                });
                if escape(c.ctx) {
                    choice = Choice::Secondary;
                }
                match choice {
                    Choice::Primary if has_choice => {
                        if let Some(request) = request.take() {
                            let device = request.devices()[*selected].clone();
                            if let Err(error) = request.pick_device(&device) {
                                log::warn!("failed to send device selection: {error}");
                            }
                        }
                        false
                    }
                    Choice::Secondary => {
                        if let Some(request) = request.take()
                            && let Err(error) = request.cancel()
                        {
                            log::warn!("failed to send cancellation: {error}");
                        }
                        false
                    }
                    _ => true,
                }
            }
            Dialog::SelectElement(prompt) => {
                let Some(select) = prompt.as_mut() else { return false };
                let anchor = to_content_rect(c.ctx, c.content_rect, select.position()).left_bottom();
                let multiple = select.allow_select_multiple();
                let mut selected = select.selected_options();
                let mut close = false;
                let options = select.options().to_vec();
                let shown = popup(c.ctx, "select", anchor, c.content_rect, &c.p, |ui| {
                    ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                        for entry in &options {
                            match entry {
                                SelectElementOptionOrOptgroup::Option(option) => {
                                    option_row(ui, option, &mut selected, &mut close, false, multiple);
                                }
                                SelectElementOptionOrOptgroup::Optgroup { label, options } => {
                                    ui.label(RichText::new(label).strong());
                                    for option in options {
                                        option_row(ui, option, &mut selected, &mut close, true, multiple);
                                    }
                                }
                            }
                        }
                    });
                });
                if shown.response.clicked_elsewhere() || escape(c.ctx) {
                    close = true;
                }
                select.select(selected);
                if close {
                    if let Some(select) = prompt.take() {
                        select.submit();
                    }
                    return false;
                }
                true
            }
            Dialog::ColorPicker { color, picker } => {
                let Some(prompt) = picker.as_mut() else { return false };
                let anchor = to_content_rect(c.ctx, c.content_rect, prompt.position()).left_bottom();
                let mut choice = Choice::None;
                let shown = popup(c.ctx, "color", anchor, c.content_rect, &c.p, |ui| {
                    egui::widgets::color_picker::color_picker_color32(
                        ui,
                        color,
                        egui::widgets::color_picker::Alpha::Opaque,
                    );
                    ui.add_space(8.0);
                    choice = buttons(ui, tr(c.lang, "Select", "Выбрать"), Some(tr(c.lang, "Cancel", "Отмена")));
                });
                if shown.response.clicked_elsewhere() || escape(c.ctx) {
                    choice = Choice::Secondary;
                }
                match choice {
                    Choice::None => true,
                    Choice::Primary => {
                        prompt.select(Some(RgbColor { red: color.r(), green: color.g(), blue: color.b() }));
                        if let Some(prompt) = picker.take() {
                            prompt.submit();
                        }
                        false
                    }
                    Choice::Secondary => {
                        prompt.select(None);
                        if let Some(prompt) = picker.take() {
                            prompt.submit();
                        }
                        false
                    }
                }
            }
            Dialog::ContextMenu(menu) => {
                let Some(context_menu) = menu.as_ref() else { return false };
                let anchor = to_content_rect(c.ctx, c.content_rect, context_menu.position()).left_bottom();
                let link = context_menu.element_info().link_url.clone();
                let mut picked: Option<ContextMenuAction> = None;
                let mut open_link = false;
                let lang = c.lang;
                let shown = popup(c.ctx, "context", anchor, c.content_rect, &c.p, |ui| {
                    if link.is_some() {
                        if menu_row(ui, tr(lang, "Open link in new tab", "Открыть ссылку в новой вкладке"), true) {
                            open_link = true;
                        }
                        ui.separator();
                    }
                    for item in context_menu.items() {
                        match item {
                            ContextMenuItem::Item { label, action, enabled } => {
                                // Our own "Open link in new tab" replaces Servo's duplicate.
                                if link.is_some() && *action == ContextMenuAction::OpenLinkInNewWebView {
                                    continue;
                                }
                                if menu_row(ui, &action_label(lang, *action, label), *enabled) {
                                    picked = Some(*action);
                                }
                            }
                            ContextMenuItem::Separator => {
                                ui.separator();
                            }
                        }
                    }
                });
                if open_link {
                    if let Some(url) = link {
                        c.requests.push(DialogRequest::OpenInNewTab(url));
                    }
                    if let Some(menu) = menu.take() {
                        menu.dismiss();
                    }
                    return false;
                }
                if let Some(action) = picked {
                    if let Some(menu) = menu.take() {
                        menu.select(action);
                    }
                    return false;
                }
                if shown.response.clicked_elsewhere() || escape(c.ctx) {
                    if let Some(menu) = menu.take() {
                        menu.dismiss();
                    }
                    return false;
                }
                true
            }
        }
    }
}

fn menu_row(ui: &mut Ui, label: &str, enabled: bool) -> bool {
    let button = Button::new(label).frame(false).wrap_mode(egui::TextWrapMode::Extend).min_size(vec2(MIN_WIDTH, 0.0));
    ui.add_enabled(enabled, button).clicked()
}

fn option_row(
    ui: &mut Ui,
    option: &SelectElementOption,
    selected: &mut Vec<usize>,
    close: &mut bool,
    in_group: bool,
    multiple: bool,
) {
    let checked = selected.contains(&option.id);
    let text = if in_group { format!("   {}", option.label) } else { option.label.clone() };
    let text = if option.is_disabled { RichText::new(text).strikethrough() } else { RichText::new(text) };
    let response = ui
        .allocate_ui_with_layout(
            vec2(ui.available_width(), 0.0),
            Layout::top_down_justified(Align::LEFT),
            |ui| ui.selectable_label(checked, text),
        )
        .inner;
    if response.clicked() && !option.is_disabled {
        if multiple {
            if let Some(position) = selected.iter().position(|id| *id == option.id) {
                selected.remove(position);
            } else {
                selected.push(option.id);
            }
        } else {
            selected.clear();
            selected.push(option.id);
            *close = true;
        }
    }
    if response.hovered() && option.is_disabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
    }
}

struct Entry {
    /// Servo's id for controls it can hide again (`hide_control`).
    id: Option<EmbedderControlId>,
    dialog: Dialog,
}

/// Port of servoshell desktop/dialog.rs (MPL-2.0), restyled with friebrogz_ui::theme and
/// translated (friebrogz_ui::Lang). One stack of dialogs per WebView.
#[derive(Default)]
pub struct Dialogs {
    stacks: HashMap<WebViewId, Vec<Entry>>,
    origins: HashMap<WebViewId, String>,
    requests: Vec<DialogRequest>,
}

impl Dialogs {
    pub fn new() -> Dialogs {
        Dialogs::default()
    }

    fn push(&mut self, webview: WebViewId, id: Option<EmbedderControlId>, dialog: Dialog) {
        self.stacks.entry(webview).or_default().push(Entry { id, dialog });
    }

    /// Records the page URL of a WebView; its host is shown in that WebView's page dialogs.
    /// Call on every URL change.
    pub fn set_page_url(&mut self, webview: WebViewId, url: &Url) {
        self.origins.insert(webview, display_origin(url));
    }

    pub fn show_control(
        &mut self,
        webview: WebViewId,
        control: EmbedderControl,
        window: &Window,
        wake: Box<dyn Fn() + Send + Sync>,
    ) {
        let id = control.id();
        let dialog = match control {
            EmbedderControl::SelectElement(select) => Dialog::SelectElement(Some(select)),
            EmbedderControl::ColorPicker(picker) => {
                let color = picker
                    .current_color()
                    .map(|c| egui::Color32::from_rgb(c.red, c.green, c.blue))
                    .unwrap_or_default();
                Dialog::ColorPicker { color, picker: Some(picker) }
            }
            EmbedderControl::FilePicker(picker) => Dialog::file(picker, window, wake),
            EmbedderControl::SimpleDialog(dialog) => match dialog {
                SimpleDialog::Alert(d) => Dialog::Alert(Some(d)),
                SimpleDialog::Confirm(d) => Dialog::Confirm(Some(d)),
                SimpleDialog::Prompt(d) => Dialog::Prompt(Some(d)),
            },
            EmbedderControl::ContextMenu(menu) => Dialog::ContextMenu(Some(menu)),
            // IME and tooltips are handled by the shell.
            _ => return,
        };
        self.push(webview, Some(id), dialog);
    }

    pub fn hide_control(&mut self, webview: WebViewId, id: EmbedderControlId) {
        if let Some(stack) = self.stacks.get_mut(&webview) {
            stack.retain(|entry| entry.id != Some(id));
            if stack.is_empty() {
                self.stacks.remove(&webview);
            }
        }
    }

    pub fn permission(&mut self, webview: WebViewId, request: PermissionRequest) {
        let feature = request.feature();
        self.push(webview, None, Dialog::Permission { feature, request: Some(request) });
    }

    pub fn authentication(&mut self, webview: WebViewId, request: AuthenticationRequest) {
        let dialog =
            Dialog::Authentication { username: String::new(), password: String::new(), request: Some(request) };
        self.push(webview, None, dialog);
    }

    /// Web Bluetooth device chooser (not part of the base contract; appended).
    pub fn bluetooth_device(&mut self, webview: WebViewId, request: BluetoothDeviceSelectionRequest) {
        self.push(webview, None, Dialog::SelectDevice { request: Some(request), selected: 0 });
    }

    pub fn remove_webview(&mut self, webview: WebViewId) {
        self.stacks.remove(&webview);
        self.origins.remove(&webview);
    }

    /// True while the WebView has a dialog; blocks page mouse input.
    pub fn has_dialog(&self, webview: WebViewId) -> bool {
        self.stacks.get(&webview).is_some_and(|stack| !stack.is_empty())
    }

    /// Draws the active WebView's top dialog over `content_rect`; returns true while any is open.
    pub fn show(&mut self, ctx: &egui::Context, lang: Lang, active: Option<WebViewId>, content_rect: Rect) -> bool {
        let Some(active) = active else { return false };
        let Some(stack) = self.stacks.get_mut(&active) else { return false };
        let Some(top) = stack.last_mut() else { return false };

        let origin = self.origins.get(&active).map_or("", String::as_str);
        let mut c = Ctx {
            ctx,
            lang,
            content_rect,
            p: theme::palette(ctx.global_style().visuals.dark_mode),
            origin,
            requests: &mut self.requests,
        };
        if !top.dialog.update(&mut c) {
            stack.pop();
            // The next dialog in the stack draws on the following frame.
            ctx.request_repaint();
        }
        let open = !stack.is_empty();
        if !open {
            self.stacks.remove(&active);
        }
        open
    }

    /// Context-menu actions that need the browser (open link in new tab).
    pub fn take_requests(&mut self) -> Vec<DialogRequest> {
        std::mem::take(&mut self.requests)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEATURES: [PermissionFeature; 12] = [
        PermissionFeature::Geolocation,
        PermissionFeature::Notifications,
        PermissionFeature::Push,
        PermissionFeature::Midi,
        PermissionFeature::Camera,
        PermissionFeature::Microphone,
        PermissionFeature::Speaker,
        PermissionFeature::DeviceInfo,
        PermissionFeature::BackgroundSync,
        PermissionFeature::Bluetooth,
        PermissionFeature::PersistentStorage,
        PermissionFeature::Gamepad,
    ];

    #[test]
    fn permission_text_is_plain_words_in_both_languages() {
        for feature in FEATURES {
            let en = permission_message(Lang::En, "example.com", feature);
            let ru = permission_message(Lang::Ru, "example.com", feature);
            assert!(en.starts_with("example.com wants to access "), "{en}");
            assert!(ru.starts_with("example.com запрашивает доступ к "), "{ru}");
            assert!(!en.contains("::") && !en.contains('('), "{en}");
            assert_ne!(en, ru);
        }
    }

    #[test]
    fn permission_text_without_origin_names_the_page() {
        assert_eq!(permission_message(Lang::En, "", PermissionFeature::Camera), "This page wants to access your camera.");
    }

    #[test]
    fn origin_shows_host_and_port() {
        assert_eq!(display_origin(&Url::parse("https://a.example.com/x?y").unwrap()), "a.example.com");
        assert_eq!(display_origin(&Url::parse("http://localhost:8080/").unwrap()), "localhost:8080");
        assert_eq!(display_origin(&Url::parse("data:text/plain,hi").unwrap()), "data:text/plain,hi");
    }

    #[test]
    fn russian_menu_labels_are_translated_and_english_keeps_servo_text() {
        assert_eq!(action_label(Lang::En, ContextMenuAction::Copy, "Copy"), "Copy");
        assert_eq!(action_label(Lang::Ru, ContextMenuAction::Copy, "Copy"), "Копировать");
    }
}
