pub(super) struct Filter {
    pending: String,
    open: String,
    close: String,
    inside: bool,
}

impl Filter {
    pub(super) fn new(open: &str, close: &str) -> Self {
        Self {
            pending: String::new(),
            open: open.to_string(),
            close: close.to_string(),
            inside: false,
        }
    }

    pub(super) fn push(&mut self, fragment: &str) -> (String, String) {
        self.pending.push_str(fragment);
        let mut visible = String::new();
        let mut extracted = String::new();
        loop {
            let delimiter = if self.inside { &self.close } else { &self.open };
            if let Some(index) = self.pending.find(delimiter) {
                if self.inside {
                    extracted.push_str(&self.pending[..index]);
                } else {
                    visible.push_str(&self.pending[..index]);
                }
                self.pending.drain(..index + delimiter.len());
                self.inside = !self.inside;
                continue;
            }
            let keep = (0..=delimiter.len())
                .filter(|length| delimiter.is_char_boundary(*length))
                .filter(|length| self.pending.ends_with(&delimiter[..*length]))
                .max()
                .unwrap_or(0);
            let emit = self.pending.len().saturating_sub(keep);
            if self.inside {
                extracted.push_str(&self.pending[..emit]);
            } else {
                visible.push_str(&self.pending[..emit]);
            }
            self.pending.drain(..emit);
            break;
        }
        (visible, extracted)
    }

    pub(super) fn finish(&mut self) -> (String, String) {
        let pending = std::mem::take(&mut self.pending);
        if self.inside {
            (String::new(), pending)
        } else {
            (pending, String::new())
        }
    }
}
