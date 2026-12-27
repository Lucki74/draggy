//! macOS centers the window buttons in a toolbar, so an empty one puts them in the middle of the page's top row.
//! Tauri's own setting for their place does nothing here, since wry skips it under Tauri's `unstable` feature.

use std::ptr::NonNull;
use std::sync::Once;

use block2::RcBlock;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSToolbar, NSWindow, NSWindowDidExitFullScreenNotification, NSWindowToolbarStyle,
    NSWindowWillEnterFullScreenNotification,
};
use objc2_foundation::{NSNotification, NSNotificationCenter};

/// Gives the window its empty toolbar. Full screen has no buttons and would show the toolbar as a bar over the page,
/// so it hides for that time.
pub fn center_window_buttons(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    static WATCH_FULL_SCREEN: Once = Once::new();
    let handle = window.clone();
    window.run_on_main_thread(move || {
        let (Ok(pointer), Some(main_thread)) = (handle.ns_window(), MainThreadMarker::new()) else {
            return;
        };
        // SAFETY: Tauri's pointer is the live NSWindow of `handle`, and this runs on the main thread.
        let window = unsafe { &*(pointer as *const NSWindow) };
        window.setToolbarStyle(NSWindowToolbarStyle::Unified);
        // It has no identifier, since AppKit keeps toolbars that share one in the same state.
        window.setToolbar(Some(&NSToolbar::init(NSToolbar::alloc(main_thread))));
        WATCH_FULL_SCREEN.call_once(watch_full_screen);
    })
}

/// Watches every window at once: an observer of a single one would outlive it and answer for the next at its address.
/// The toolbar returns once full screen has ended, because AppKit keeps it hidden until then.
fn watch_full_screen() {
    // SAFETY: both names are constants that AppKit exports.
    let (enter, exit) = unsafe {
        (
            NSWindowWillEnterFullScreenNotification,
            NSWindowDidExitFullScreenNotification,
        )
    };
    for (name, shown) in [(enter, false), (exit, true)] {
        let block = RcBlock::new(move |notification: NonNull<NSNotification>| {
            // SAFETY: AppKit passes a live notification.
            let sender = unsafe { notification.as_ref() }.object();
            let window = sender.and_then(|sender| sender.downcast::<NSWindow>().ok());
            if let Some(toolbar) = window.and_then(|window| window.toolbar()) {
                toolbar.setVisible(shown);
            }
        });
        // SAFETY: AppKit posts both on the main thread, where the block touches the window.
        unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(name),
                None,
                None,
                &block,
            );
        }
    }
}
