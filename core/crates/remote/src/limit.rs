//! The rate limit on each device: a bucket of calls that refills over time.

/// Calls a device may make at once. Opening a chat makes a few, and so does typing in a terminal.
pub const BURST: f64 = 200.0;
/// Calls that come back each second.
pub const PER_SECOND: f64 = 40.0;

#[derive(Clone, Debug)]
pub struct Bucket {
    tokens: f64,
    at: f64,
}

impl Bucket {
    pub fn new(now: f64) -> Self {
        Self {
            tokens: BURST,
            at: now,
        }
    }

    /// Takes one call if there is one left at `now`, in seconds.
    pub fn take(&mut self, now: f64) -> bool {
        let elapsed = (now - self.at).max(0.0);
        self.tokens = (self.tokens + elapsed * PER_SECOND).min(BURST);
        self.at = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}
