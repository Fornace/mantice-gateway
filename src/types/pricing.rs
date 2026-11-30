#[derive(Clone, Copy, Debug)]
pub struct TokenPrices {
    pub(crate) input: f64,
    pub(crate) cached_input: f64,
    pub(crate) output: f64,
}
#[derive(Clone, Debug)]
pub struct IdleHours {
    pub(crate) start_hour_utc: u64,
    pub(crate) end_hour_utc: u64,
    pub(crate) prices: TokenPrices,
}
impl IdleHours {
    pub(crate) fn next_at(&self, now: u64) -> u64 {
        if self.active(now) {
            return now;
        }
        let today = now / 86400 * 86400 + self.start_hour_utc * 3600;
        if today > now {
            today
        } else {
            today.saturating_add(86400)
        }
    }
    pub(crate) fn active(&self, now: u64) -> bool {
        let hour = (now / 3600) % 24;
        if self.start_hour_utc < self.end_hour_utc {
            (self.start_hour_utc..self.end_hour_utc).contains(&hour)
        } else {
            hour >= self.start_hour_utc || hour < self.end_hour_utc
        }
    }
}
