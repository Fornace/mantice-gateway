use std::sync::Mutex;

#[derive(Default)]
struct State {
    active: usize,
    quiescing: bool,
}

pub(crate) struct InferenceAdmission {
    state: Mutex<State>,
}

impl InferenceAdmission {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(State::default()),
        }
    }

    pub(crate) fn try_admit(&self) -> bool {
        let mut state = self.state.lock().expect("inference admission lock");
        if state.quiescing {
            return false;
        }
        state.active += 1;
        true
    }

    pub(crate) fn finish(&self) {
        let mut state = self.state.lock().expect("inference admission lock");
        debug_assert!(state.active > 0);
        state.active = state.active.saturating_sub(1);
    }

    pub(crate) fn quiesce_if_idle(&self) -> Result<(), usize> {
        let mut state = self.state.lock().expect("inference admission lock");
        if state.active > 0 {
            return Err(state.active);
        }
        state.quiescing = true;
        Ok(())
    }

    pub(crate) fn quiesce(&self) -> usize {
        let mut state = self.state.lock().expect("inference admission lock");
        state.quiescing = true;
        state.active
    }

    pub(crate) fn resume(&self) -> usize {
        let mut state = self.state.lock().expect("inference admission lock");
        state.quiescing = false;
        state.active
    }

    pub(crate) fn snapshot(&self) -> (usize, bool) {
        let state = self.state.lock().expect("inference admission lock");
        (state.active, state.quiescing)
    }
}
