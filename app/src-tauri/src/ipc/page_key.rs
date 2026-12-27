//! A key the main window's page gets as it loads, before it shows any frame. Every command of that window carries it, so a
//! command is answered only when the page itself sent it.

use std::sync::{Mutex, PoisonError};

struct State {
    key: Option<String>,
    /// A page began to load and has not asked yet.
    awaited: bool,
}

pub struct PageKey(Mutex<State>);

impl Default for PageKey {
    fn default() -> Self {
        Self(Mutex::new(State {
            key: None,
            awaited: true,
        }))
    }
}

impl PageKey {
    /// The window itself shows an app page from now on, so the next one to ask is that page.
    pub fn page_loads(&self) {
        self.lock().awaited = true;
    }

    /// The key, once for each load of the page.
    pub fn take(&self) -> Option<String> {
        let mut state = self.lock();
        if !std::mem::take(&mut state.awaited) {
            return None;
        }
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).ok()?;
        let key: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        state.key = Some(key.clone());
        Some(key)
    }

    pub fn is_held_by(&self, sender: Option<&str>) -> bool {
        let state = self.lock();
        state.key.is_some() && state.key.as_deref() == sender
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::PageKey;

    #[test]
    fn the_first_to_ask_gets_the_key_and_a_frame_after_it_gets_none() {
        let keys = PageKey::default();
        assert!(!keys.is_held_by(None));
        assert!(!keys.is_held_by(Some("")));
        let page = keys.take().expect("the page's key");
        assert_eq!(keys.take(), None);
        assert!(keys.is_held_by(Some(&page)));
        for sender in [None, Some(""), Some("0123456789abcdef0123456789abcdef")] {
            assert!(!keys.is_held_by(sender), "{sender:?}");
        }
    }

    #[test]
    fn a_reloaded_page_gets_a_new_key_and_the_old_one_ends() {
        let keys = PageKey::default();
        let first = keys.take().expect("a key");
        keys.page_loads();
        assert!(keys.is_held_by(Some(&first)));
        let second = keys.take().expect("a key for the reloaded page");
        assert!(keys.is_held_by(Some(&second)));
        assert!(!keys.is_held_by(Some(&first)));
    }
}
