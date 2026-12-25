//! Events other threads (and Servo) send to the winit event loop.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use servo::EventLoopWaker;
use winit::event_loop::EventLoopProxy;

#[derive(Debug)]
pub enum UserEvent {
    /// Servo has work for `spin_event_loop`.
    Waker,
    /// egui asked for a repaint after `Duration` (zero = now).
    Repaint(Duration),
    /// The memory monitor saw pressure change or the footprint move.
    MemoryTick,
    /// A filter list update finished.
    FilterUpdate,
}

/// Sends `UserEvent`s from any thread. Also the engine's `EventLoopWaker`.
#[derive(Clone)]
pub struct Waker {
    proxy: Arc<Mutex<EventLoopProxy<UserEvent>>>,
}

impl Waker {
    pub fn new(proxy: EventLoopProxy<UserEvent>) -> Waker {
        Waker { proxy: Arc::new(Mutex::new(proxy)) }
    }

    pub fn send(&self, event: UserEvent) {
        let proxy = self.proxy.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Err(err) = proxy.send_event(event) {
            log::debug!("event loop is gone: {err}");
        }
    }
}

impl EventLoopWaker for Waker {
    fn wake(&self) {
        self.send(UserEvent::Waker);
    }

    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }
}
