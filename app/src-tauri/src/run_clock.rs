//! The clock of a research run: the date, and a time that stands still while the computer sleeps.

use std::time::{SystemTime, UNIX_EPOCH};

use draggy_research::ports::Clock;

pub struct RunClock;

impl Clock for RunClock {
    fn now_ms(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| whole_ms(since.as_millis()))
    }

    // `Instant` goes on through a sleep on Windows.
    #[cfg(windows)]
    fn awake_ms(&self) -> i64 {
        use windows_sys::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime;
        let mut tenth_microseconds = 0;
        // SAFETY: the call only writes the number it is given.
        unsafe { QueryUnbiasedInterruptTime(&mut tenth_microseconds) };
        whole_ms(u128::from(tenth_microseconds / 10_000))
    }

    #[cfg(not(windows))]
    fn awake_ms(&self) -> i64 {
        use std::sync::LazyLock;
        use std::time::Instant;
        static START: LazyLock<Instant> = LazyLock::new(Instant::now);
        whole_ms(START.elapsed().as_millis())
    }
}

fn whole_ms(ms: u128) -> i64 {
    i64::try_from(ms).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_clocks_count_milliseconds() {
        let (now, awake) = (RunClock.now_ms(), RunClock.awake_ms());
        std::thread::sleep(std::time::Duration::from_millis(50));
        for passed in [RunClock.now_ms() - now, RunClock.awake_ms() - awake] {
            assert!((40..5_000).contains(&passed), "{passed}");
        }
    }
}
