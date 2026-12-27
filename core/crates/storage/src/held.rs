//! Waiting out another program that holds one of Draggy's files for a moment, as a virus scanner on Windows does.
//! Elsewhere an open file can still be read and replaced, so nothing waits there.

use std::cell::Cell;
use std::fs;
use std::io;
use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

/// The pauses between the tries, half a second together. A save reads and replaces, so it waits a second at most.
const PAUSES: [Duration; 6] = [
    Duration::from_millis(10),
    Duration::from_millis(20),
    Duration::from_millis(40),
    Duration::from_millis(80),
    Duration::from_millis(150),
    Duration::from_millis(200),
];

thread_local! {
    static WAITS: Cell<bool> = const { Cell::new(true) };
}

/// The file calls behind the saved keys, so that a test can make them fail.
pub trait Files: Send + Sync {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        fs::read(path)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }

    /// Whether the error says that another program has the file, which is usually over at once.
    fn held(&self, error: &io::Error) -> bool {
        // Access denied, a sharing violation and a lock violation.
        cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33))
    }
}

/// The real files.
pub struct Disk;

impl Files for Disk {}

/// Runs `attempt` again while another program holds the file, and gives back its last answer.
pub fn wait_out<T>(files: &dyn Files, mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for pause in PAUSES {
        match attempt() {
            Err(error) if WAITS.get() && files.held(&error) => sleep(pause),
            answer => return answer,
        }
    }
    attempt()
}

/// Runs `work` with one try for each file, for a file that a full wait did not free.
pub fn without_waiting<T>(work: impl FnOnce() -> T) -> T {
    let before = WAITS.replace(false);
    let answer = work();
    WAITS.set(before);
    answer
}

/// Makes this thread never wait for a file. The thread that draws the window calls it once.
pub fn never_wait_on_this_thread() {
    WAITS.set(false);
}

/// Files whose first `failures` calls find the file held.
#[cfg(test)]
pub(crate) mod testing {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[derive(Clone, Default)]
    pub(crate) struct HeldFiles {
        reads: Arc<AtomicUsize>,
        renames: Arc<AtomicUsize>,
        tries: Arc<AtomicUsize>,
    }

    impl HeldFiles {
        /// The next `count` reads fail. `usize::MAX` never lets one through.
        pub(crate) fn hold_reads(&self, count: usize) {
            self.reads.store(count, Ordering::SeqCst);
        }

        pub(crate) fn hold_renames(&self, count: usize) {
            self.renames.store(count, Ordering::SeqCst);
        }

        /// The calls made since this was last asked.
        pub(crate) fn tries(&self) -> usize {
            self.tries.swap(0, Ordering::SeqCst)
        }

        fn call(&self, left: &AtomicUsize) -> io::Result<()> {
            self.tries.fetch_add(1, Ordering::SeqCst);
            match left.load(Ordering::SeqCst) {
                0 => Ok(()),
                count => {
                    if count != usize::MAX {
                        left.store(count - 1, Ordering::SeqCst);
                    }
                    Err(io::ErrorKind::PermissionDenied.into())
                }
            }
        }
    }

    impl Files for HeldFiles {
        fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
            self.call(&self.reads)?;
            fs::read(path)
        }

        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            self.call(&self.renames)?;
            fs::rename(from, to)
        }

        fn held(&self, error: &io::Error) -> bool {
            error.kind() == io::ErrorKind::PermissionDenied
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::testing::HeldFiles;
    use super::*;

    fn read(files: &HeldFiles) -> io::Result<Vec<u8>> {
        wait_out(files, || files.read(Path::new("held")))
    }

    #[test]
    fn a_file_that_is_never_free_is_given_up_after_half_a_second() {
        let files = HeldFiles::default();
        files.hold_reads(usize::MAX);
        let begun = Instant::now();

        let answer = read(&files);

        assert_eq!(
            answer.map_err(|error| error.kind()),
            Err(io::ErrorKind::PermissionDenied)
        );
        assert_eq!(files.tries(), PAUSES.len() + 1);
        assert!(begun.elapsed() >= PAUSES.iter().sum());
        assert_eq!(PAUSES.iter().sum::<Duration>(), Duration::from_millis(500));
    }

    #[test]
    fn an_error_that_waiting_cannot_cure_is_answered_at_once() {
        let files = HeldFiles::default();

        let answer = wait_out(&files, || files.read(Path::new("no such file")));

        assert_eq!(
            answer.map_err(|error| error.kind()),
            Err(io::ErrorKind::NotFound)
        );
        assert_eq!(files.tries(), 1);
    }

    #[test]
    fn the_window_thread_never_waits() {
        let files = HeldFiles::default();
        files.hold_reads(usize::MAX);
        let tries = std::thread::spawn(move || {
            never_wait_on_this_thread();
            without_waiting(|| ());
            drop(read(&files));
            files.tries()
        });

        assert_eq!(tries.join().expect("thread"), 1);
    }
}
