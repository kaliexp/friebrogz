//! UI strings in English and Russian. One table per language; parametrized text uses helpers.

use crate::model::Lang;
use crate::util::AgeUnit;

pub struct Strings {
    pub new_tab: &'static str,
    pub search_or_address: &'static str,
    pub search_start: &'static str,
    pub back: &'static str,
    pub forward: &'static str,
    pub reload: &'static str,
    pub secure: &'static str,

    pub pin: &'static str,
    pub unpin: &'static str,
    pub add_essentials: &'static str,
    pub remove_essentials: &'static str,
    pub duplicate: &'static str,
    pub unload: &'static str,
    pub move_to_workspace: &'static str,
    pub close: &'static str,
    pub pinned_tab: &'static str,
    pub playing_audio: &'static str,
    pub tab_crashed: &'static str,
    pub unloaded: &'static str,

    pub new_workspace: &'static str,
    pub rename: &'static str,
    pub workspace_icon: &'static str,
    pub workspace_accent: &'static str,
    pub delete: &'static str,
    pub letter: &'static str,

    pub compact_mode: &'static str,
    pub settings: &'static str,
    pub free_memory: &'static str,
    pub memory: &'static str,

    pub adblock_title: &'static str,
    pub blocked_on_page: &'static str,
    pub block_on_site: &'static str,
    pub adblock_off_global: &'static str,

    pub crash_title: &'static str,
    pub reload_page: &'static str,

    pub close_settings: &'static str,
    pub general: &'static str,
    pub memory_section: &'static str,
    pub adblock_section: &'static str,
    pub extensions_section: &'static str,
    pub privacy: &'static str,
    pub about: &'static str,

    pub language: &'static str,
    pub lang_auto: &'static str,
    pub lang_en: &'static str,
    pub lang_ru: &'static str,
    pub search_engine: &'static str,
    pub restore_session: &'static str,
    pub theme: &'static str,
    pub theme_system: &'static str,
    pub theme_light: &'static str,
    pub theme_dark: &'static str,

    pub max_live_tabs: &'static str,
    pub unload_after: &'static str,
    pub minutes_never: &'static str,
    pub minutes_unit: &'static str,
    pub unload_on_pressure: &'static str,
    pub process_mode: &'static str,
    pub process_multi: &'static str,
    pub process_single: &'static str,
    pub applies_after_restart: &'static str,
    pub jit: &'static str,
    pub jit_hint: &'static str,

    pub adblock_enabled: &'static str,
    pub cosmetic: &'static str,
    pub filter_lists: &'static str,
    pub update_now: &'static str,
    pub updating: &'static str,
    pub never_updated: &'static str,
    pub site_exceptions: &'static str,
    pub no_exceptions: &'static str,
    pub remove: &'static str,

    pub install_from_file: &'static str,
    pub load_unpacked: &'static str,
    pub confirm_remove: &'static str,
    pub cancel: &'static str,
    pub no_extensions: &'static str,

    pub clear_history: &'static str,
    pub clear_history_hint: &'static str,
    pub confirm_clear: &'static str,

    pub version: &'static str,
    pub engine: &'static str,
    pub tagline: &'static str,
    pub effects: &'static str,
    pub effects_hint: &'static str,
}

pub fn strings(lang: Lang) -> &'static Strings {
    match lang {
        Lang::En => &EN,
        Lang::Ru => &RU,
    }
}

impl Strings {
    pub fn rule_count(&self, lang: Lang, n: usize) -> String {
        match lang {
            Lang::En => format!("{n} rules"),
            Lang::Ru => format!("Правил: {n}"),
        }
    }

    pub fn live_tabs(&self, lang: Lang, live: usize, total: usize) -> String {
        match lang {
            Lang::En => format!("Live tabs: {live} of {total}"),
            Lang::Ru => format!("В памяти: {live} из {total}"),
        }
    }

    pub fn last_update(&self, lang: Lang, n: u64, unit: AgeUnit) -> String {
        match lang {
            Lang::En => {
                let word = match unit {
                    AgeUnit::Second => "s",
                    AgeUnit::Minute => "min",
                    AgeUnit::Hour => "h",
                    AgeUnit::Day => "d",
                };
                format!("Updated {n} {word} ago")
            }
            Lang::Ru => {
                let word = match unit {
                    AgeUnit::Second => "с",
                    AgeUnit::Minute => "мин",
                    AgeUnit::Hour => "ч",
                    AgeUnit::Day => "дн",
                };
                format!("Обновлено {n} {word} назад")
            }
        }
    }

    pub fn update_failed(&self, lang: Lang, err: &str) -> String {
        match lang {
            Lang::En => format!("Update failed: {err}"),
            Lang::Ru => format!("Не удалось обновить: {err}"),
        }
    }
}

static EN: Strings = Strings {
    new_tab: "New tab",
    search_or_address: "Search or enter address",
    search_start: "Search the web",
    back: "Back",
    forward: "Forward",
    reload: "Reload",
    secure: "Secure connection",

    pin: "Pin tab",
    unpin: "Unpin tab",
    add_essentials: "Add to Essentials",
    remove_essentials: "Remove from Essentials",
    duplicate: "Duplicate",
    unload: "Free memory",
    move_to_workspace: "Move to workspace",
    close: "Close",
    pinned_tab: "Pinned",
    playing_audio: "Playing audio",
    tab_crashed: "This tab crashed",
    unloaded: "Not in memory",

    new_workspace: "New workspace",
    rename: "Rename",
    workspace_icon: "Icon",
    workspace_accent: "Accent",
    delete: "Delete",
    letter: "Letter",

    compact_mode: "Compact mode",
    settings: "Settings",
    free_memory: "Free memory",
    memory: "Memory",

    adblock_title: "Ad blocker",
    blocked_on_page: "Blocked on this page",
    block_on_site: "Block on this site",
    adblock_off_global: "Turned off in settings",

    crash_title: "This page crashed",
    reload_page: "Reload page",

    close_settings: "Back to page",
    general: "General",
    memory_section: "Memory",
    adblock_section: "Ad blocker",
    extensions_section: "Extensions",
    privacy: "Privacy",
    about: "About",

    language: "Language",
    lang_auto: "Automatic",
    lang_en: "English",
    lang_ru: "Russian",
    search_engine: "Search engine",
    restore_session: "Restore tabs on startup",
    theme: "Theme",
    theme_system: "System",
    theme_light: "Light",
    theme_dark: "Dark",

    max_live_tabs: "Tabs kept in memory",
    unload_after: "Unload idle tabs after",
    minutes_never: "never",
    minutes_unit: "min",
    unload_on_pressure: "Unload tabs when memory is low",
    process_mode: "Process mode",
    process_multi: "One process per site",
    process_single: "Single process",
    applies_after_restart: "Applies after restart",
    jit: "JavaScript JIT",
    jit_hint: "Applies after restart. Off saves memory, pages run slower.",

    adblock_enabled: "Block ads and trackers",
    cosmetic: "Hide ad placeholders (cosmetic filtering)",
    filter_lists: "Filter lists",
    update_now: "Update now",
    updating: "Updating...",
    never_updated: "Not updated yet",
    site_exceptions: "Sites where blocking is off",
    no_exceptions: "No exceptions",
    remove: "Remove",

    install_from_file: "Install from file...",
    load_unpacked: "Load unpacked...",
    confirm_remove: "Remove for good",
    cancel: "Cancel",
    no_extensions: "No extensions installed",

    clear_history: "Clear history",
    clear_history_hint: "Removes visited pages and address bar suggestions.",
    confirm_clear: "Clear for good",

    version: "Version",
    engine: "Engine",
    tagline: "A small, memory-frugal browser",
    effects: "Animated effects",
    effects_hint: "Sparkles, shimmer and glow while you use the browser. They freeze when idle; off removes them.",
};

static RU: Strings = Strings {
    new_tab: "Новая вкладка",
    search_or_address: "Поиск или адрес",
    search_start: "Поиск в интернете",
    back: "Назад",
    forward: "Вперёд",
    reload: "Обновить",
    secure: "Защищённое соединение",

    pin: "Закрепить",
    unpin: "Открепить",
    add_essentials: "Добавить в Основное",
    remove_essentials: "Убрать из Основного",
    duplicate: "Дублировать",
    unload: "Выгрузить из памяти",
    move_to_workspace: "Переместить в пространство",
    close: "Закрыть",
    pinned_tab: "Закреплена",
    playing_audio: "Воспроизводит звук",
    tab_crashed: "Вкладка аварийно завершилась",
    unloaded: "Выгружена из памяти",

    new_workspace: "Новое пространство",
    rename: "Переименовать",
    workspace_icon: "Значок",
    workspace_accent: "Цвет",
    delete: "Удалить",
    letter: "Буква",

    compact_mode: "Компактный режим",
    settings: "Настройки",
    free_memory: "Освободить память",
    memory: "Память",

    adblock_title: "Блокировщик рекламы",
    blocked_on_page: "Заблокировано на странице",
    block_on_site: "Блокировать на этом сайте",
    adblock_off_global: "Выключен в настройках",

    crash_title: "Страница аварийно завершилась",
    reload_page: "Перезагрузить страницу",

    close_settings: "Назад к странице",
    general: "Основные",
    memory_section: "Память",
    adblock_section: "Блокировщик рекламы",
    extensions_section: "Расширения",
    privacy: "Конфиденциальность",
    about: "О программе",

    language: "Язык",
    lang_auto: "Автоматически",
    lang_en: "English",
    lang_ru: "Русский",
    search_engine: "Поисковая система",
    restore_session: "Восстанавливать вкладки при запуске",
    theme: "Тема",
    theme_system: "Системная",
    theme_light: "Светлая",
    theme_dark: "Тёмная",

    max_live_tabs: "Вкладок в памяти",
    unload_after: "Выгружать неактивные вкладки через",
    minutes_never: "никогда",
    minutes_unit: "мин",
    unload_on_pressure: "Выгружать вкладки при нехватке памяти",
    process_mode: "Режим процессов",
    process_multi: "Процесс на каждый сайт",
    process_single: "Один процесс",
    applies_after_restart: "Применится после перезапуска",
    jit: "JIT для JavaScript",
    jit_hint: "Применится после перезапуска. Выключение экономит память, страницы работают медленнее.",

    adblock_enabled: "Блокировать рекламу и трекеры",
    cosmetic: "Скрывать места под рекламу (косметическая фильтрация)",
    filter_lists: "Списки фильтров",
    update_now: "Обновить сейчас",
    updating: "Обновление...",
    never_updated: "Ещё не обновлялись",
    site_exceptions: "Сайты, где блокировка выключена",
    no_exceptions: "Исключений нет",
    remove: "Удалить",

    install_from_file: "Установить из файла...",
    load_unpacked: "Загрузить распакованное...",
    confirm_remove: "Удалить насовсем",
    cancel: "Отмена",
    no_extensions: "Расширения не установлены",

    clear_history: "Очистить историю",
    clear_history_hint: "Удаляет посещённые страницы и подсказки адресной строки.",
    confirm_clear: "Очистить насовсем",

    version: "Версия",
    engine: "Движок",
    tagline: "Небольшой браузер, бережливый к памяти",
    effects: "Анимированные эффекты",
    effects_hint: "Искры, переливы и свечение, пока вы пользуетесь браузером. В простое они замирают; выключение убирает их совсем.",
};
