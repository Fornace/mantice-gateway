use std::env;
use std::sync::Mutex;

const IDS_PER_MILLISECOND: u64 = 2_048;
const SLOT_COUNT: u64 = 2;
const SCALE: u64 = IDS_PER_MILLISECOND * SLOT_COUNT;

pub(super) struct Allocator {
    slot: u64,
    state: Mutex<State>,
}

struct State {
    millisecond: u64,
    sequence: u64,
}

impl Allocator {
    pub(super) fn new(latest: u64) -> Self {
        let slot = usize::from(env::var("MANTICE_SLOT").as_deref() == Ok("green")) as u64;
        Self {
            slot,
            state: Mutex::new(State {
                millisecond: latest.checked_div(SCALE).unwrap_or(0),
                sequence: latest.checked_rem(SCALE).unwrap_or(0) / SLOT_COUNT,
            }),
        }
    }

    pub(super) fn next(&self, now_ms: u64) -> u64 {
        let mut state = self.state.lock().expect("live event id lock");
        if now_ms > state.millisecond {
            state.millisecond = now_ms;
            state.sequence = 0;
        } else {
            state.sequence += 1;
            if state.sequence >= IDS_PER_MILLISECOND {
                state.millisecond += 1;
                state.sequence = 0;
            }
        }
        state
            .millisecond
            .saturating_mul(SCALE)
            .saturating_add(state.sequence.saturating_mul(SLOT_COUNT))
            .saturating_add(self.slot)
    }
}
