//! Friebrogz: a lightweight desktop browser on the Servo engine.

#![windows_subsystem = "windows"]

mod actions;
mod app;
mod args;
mod delegate;
mod events;
mod facts;
mod gfx;
mod input;
mod popup;
mod shell;
mod shortcuts;
mod smoke;
mod timers;
mod window;

// Linking servo-allocator installs jemalloc as the global allocator.
#[cfg(not(windows))]
use servo_allocator as _;

use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use friebrogz_core::history::History;
use friebrogz_core::paths::Paths;
use friebrogz_core::session::Session;
use friebrogz_core::settings::Settings;
use friebrogz_core::url_input;
use friebrogz_net::Net;
use friebrogz_platform::memory::{self, Monitor};
use friebrogz_tabs::Tabs;
use url::Url;
use winit::event_loop::EventLoop;

use crate::app::{App, Startup};
use crate::events::{UserEvent, Waker};

const MEMORY_SAMPLE_EVERY: Duration = Duration::from_secs(5);

/// A command line argument that names an existing file opens as a `file:` URL; anything else is
/// a URL or a search.
fn open_target(arg: &str, settings: &Settings) -> Option<Url> {
    let path = Path::new(arg);
    if path.exists() &&
        let Ok(absolute) = path.canonicalize() &&
        let Ok(url) = Url::from_file_path(absolute)
    {
        return Some(url);
    }
    url_input::resolve(arg, settings.search_template())
}

#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::System::Console;
    // SAFETY: no safety related side effects or requirements, see
    // <https://learn.microsoft.com/en-au/windows/console/freeconsole#remarks>.
    unsafe {
        // Free the console pop-up when started by double clicking. From a command line this
        // does nothing.
        let _ = Console::FreeConsole();
        // Attach to the parent's console so stdout/stderr show up when started from a terminal.
        let _ = Console::AttachConsole(Console::ATTACH_PARENT_PROCESS);
    }
}

fn run() -> Result<(), String> {
    let argv: Vec<String> = std::env::args().collect();
    let args = args::parse(&argv);

    // Smoke mode never touches the user's profile: it runs on a fresh temporary one.
    let smoke_profile = if args.smoke_test {
        Some(smoke::init(args.smoke_timeout).map_err(|err| format!("cannot prepare the smoke profile: {err}"))?)
    } else {
        None
    };
    let profile = smoke_profile.as_ref().or(args.profile.as_ref());
    let paths = match profile {
        Some(dir) => Paths::under(dir),
        None => Paths::system(),
    }
    .map_err(|err| format!("cannot prepare the profile directories: {err}"))?;

    let settings = Settings::load(&paths.settings_file());
    let mut session = Session::load(&paths.session_file());
    let saved_window = session.window;
    if !settings.restore_session {
        session = Session::default();
    }
    let history = History::load(&paths.history_file());
    let open_arg = args.open.as_deref().or(args.smoke_test.then_some(smoke::DEFAULT_URL));
    let open = open_arg.and_then(|arg| open_target(arg, &settings));

    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .map_err(|err| format!("cannot start the event loop: {err}"))?;
    let waker = Waker::new(event_loop.create_proxy());

    let filter_waker = waker.clone();
    let net = Net::new(&paths, &settings, Box::new(move || filter_waker.send(UserEvent::FilterUpdate)));
    let tabs = Tabs::from_session(session);
    let memory_waker = waker.clone();
    let monitor = Monitor::start(MEMORY_SAMPLE_EVERY, Box::new(move || memory_waker.send(UserEvent::MemoryTick)));

    let startup = Startup { settings, paths, history, tabs, net, monitor, saved_window, open };
    let mut app = App::new(startup, waker);
    event_loop.run_app(&mut app).map_err(|err| format!("event loop failed: {err}"))?;
    match app.failure {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().collect();
    if let Some(token) = args::content_process_token(&argv) {
        memory::configure_allocator();
        servo::run_content_process(token);
        return ExitCode::SUCCESS;
    }

    memory::configure_allocator();
    #[cfg(windows)]
    attach_console();
    // Not `Servo::setup_logging`: it installs its own logger and panics when one exists.
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .expect("the TLS crypto provider is installed once");

    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            log::error!("{err}");
            eprintln!("friebrogz: {err}");
            ExitCode::FAILURE
        },
    }
}
