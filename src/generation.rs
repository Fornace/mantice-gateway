use std::env;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) struct GenerationState {
    slot: String,
    serving: AtomicBool,
    background: AtomicBool,
    control_writes: AtomicBool,
}

impl GenerationState {
    pub(crate) fn from_env() -> Self {
        let slot = env::var("MANTICE_SLOT").unwrap_or_default();
        let active = slot.is_empty() || active_slot(&slot);
        Self {
            slot,
            serving: AtomicBool::new(active),
            background: AtomicBool::new(active),
            control_writes: AtomicBool::new(active),
        }
    }

    pub(crate) fn serving(&self) -> bool {
        self.serving.load(Ordering::Acquire)
    }

    pub fn background_enabled(&self) -> bool {
        self.background.load(Ordering::Acquire)
    }

    pub(crate) fn control_writes_enabled(&self) -> bool {
        self.control_writes.load(Ordering::Acquire)
    }

    pub(crate) fn freeze(&self) {
        self.background.store(false, Ordering::Release);
        self.control_writes.store(false, Ordering::Release);
    }

    pub(crate) fn activate(&self) {
        self.background.store(true, Ordering::Release);
        self.control_writes.store(true, Ordering::Release);
        self.serving.store(true, Ordering::Release);
    }

    pub(crate) fn resume(&self) {
        self.background.store(true, Ordering::Release);
        self.control_writes.store(true, Ordering::Release);
        self.serving.store(true, Ordering::Release);
    }

    pub(crate) fn drain(&self) {
        self.serving.store(false, Ordering::Release);
        self.background.store(false, Ordering::Release);
        self.control_writes.store(false, Ordering::Release);
    }

    pub(crate) fn snapshot(&self) -> (&str, bool, bool, bool) {
        (
            if self.slot.is_empty() {
                "single"
            } else {
                &self.slot
            },
            self.serving(),
            self.background_enabled(),
            self.control_writes_enabled(),
        )
    }
}

fn active_slot(slot: &str) -> bool {
    let Ok(path) = env::var("MANTICE_ACTIVE_SLOT_FILE") else {
        return slot == "blue";
    };
    if path.trim().is_empty() {
        return slot == "blue";
    }
    fs::read_to_string(path)
        .map(|value| value.trim() == slot)
        .unwrap_or(slot == "blue")
}
