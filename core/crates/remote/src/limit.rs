//! The rate limit on each device: a bucket of requests that refills over time.

/// Requests a device may send at once.
pub const BURST: f64 = 10.0;
/// Seconds for one request to come back.
pub const REFILL_SECONDS: f64 = 6.0;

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

    /// Takes one request if there is one left at `now`, in seconds.
    pub fn take(&mut self, now: f64) -> bool {
        let elapsed = (now - self.at).max(0.0);
        self.tokens = (self.tokens + elapsed / REFILL_SECONDS).min(BURST);
        self.at = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}
