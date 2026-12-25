//! Background filter list loading and updating. Worker threads send finished engines over a
//! channel and call `wake`; the main thread collects them with `poll`.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, SystemTime};

use friebrogz_blocker::{Blocker, HttpFetch};

enum Msg {
    Loaded(Option<Blocker>),
    Updated(Result<Blocker, String>),
}

#[derive(Default)]
struct State {
    updating: bool,
    loading: bool,
    /// Lists requested while an update was running; fetched next.
    queued: Option<Vec<(String, String)>>,
    last_error: Option<String>,
    last_ok: Option<SystemTime>,
    /// A finished update is newer than any cache read still in flight.
    updated_since_load: bool,
}

pub struct Updater {
    dir: PathBuf,
    wake: Arc<dyn Fn() + Send + Sync>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    state: RefCell<State>,
}

pub struct Status {
    pub updating: bool,
    pub age: Option<Duration>,
    pub last_error: Option<String>,
}

impl Updater {
    pub fn new(dir: PathBuf, wake: Arc<dyn Fn() + Send + Sync>, cache_age: Option<Duration>) -> Updater {
        let (tx, rx) = channel();
        let state = State {
            last_ok: cache_age.and_then(|age| SystemTime::now().checked_sub(age)),
            ..State::default()
        };
        Updater {
            dir,
            wake,
            tx,
            rx,
            state: RefCell::new(state),
        }
    }

    pub fn status(&self) -> Status {
        let s = self.state.borrow();
        Status {
            updating: s.updating || s.loading,
            age: s
                .last_ok
                .and_then(|t| SystemTime::now().duration_since(t).ok()),
            last_error: s.last_error.clone(),
        }
    }

    /// Fetches `lists` and rebuilds the engine. One update runs at a time; a request made
    /// meanwhile replaces any queued one and runs after it.
    pub fn start_update(&self, lists: Vec<(String, String)>) {
        let mut s = self.state.borrow_mut();
        if s.updating {
            s.queued = Some(lists);
            return;
        }
        let dir = self.dir.clone();
        let tx = self.tx.clone();
        let wake = Arc::clone(&self.wake);
        let spawned = thread::Builder::new()
            .name("friebrogz-filter-update".to_owned())
            .spawn(move || {
                let result = friebrogz_blocker::update(&dir, &lists, &HttpFetch);
                if tx.send(Msg::Updated(result)).is_ok() {
                    wake();
                }
            });
        match spawned {
            Ok(_) => {
                s.updating = true;
                s.last_error = None;
            },
            Err(e) => s.last_error = Some(format!("cannot start filter update: {e}")),
        }
    }

    /// Reads the cached engine from disk without blocking the caller.
    pub fn start_load(&self) {
        let mut s = self.state.borrow_mut();
        if s.loading {
            return;
        }
        let dir = self.dir.clone();
        let tx = self.tx.clone();
        let wake = Arc::clone(&self.wake);
        let spawned = thread::Builder::new()
            .name("friebrogz-filter-load".to_owned())
            .spawn(move || {
                if tx.send(Msg::Loaded(Blocker::load_cache(&dir))).is_ok() {
                    wake();
                }
            });
        match spawned {
            Ok(_) => {
                s.loading = true;
                s.updated_since_load = false;
            },
            Err(e) => s.last_error = Some(format!("cannot load filter cache: {e}")),
        }
    }

    /// Collects finished work. Returns whether anything changed and the newest engine, if any.
    pub fn poll(&self) -> (bool, Option<Blocker>) {
        let mut changed = false;
        let mut engine = None;
        let mut next = None;
        {
            let mut s = self.state.borrow_mut();
            while let Ok(msg) = self.rx.try_recv() {
                changed = true;
                match msg {
                    Msg::Loaded(blocker) => {
                        s.loading = false;
                        if let Some(b) = blocker
                            && !s.updated_since_load
                        {
                            engine = Some(b);
                        }
                    },
                    Msg::Updated(Ok(b)) => {
                        s.updating = false;
                        s.updated_since_load = true;
                        s.last_ok = Some(SystemTime::now());
                        s.last_error = None;
                        engine = Some(b);
                        next = s.queued.take();
                    },
                    Msg::Updated(Err(e)) => {
                        s.updating = false;
                        s.last_error = Some(e);
                        next = s.queued.take();
                    },
                }
            }
        }
        if let Some(lists) = next {
            self.start_update(lists);
        }
        (changed, engine)
    }
}
