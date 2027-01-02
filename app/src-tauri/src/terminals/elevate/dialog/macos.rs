//! The dialog as a sheet on Draggy's window. The command is in a view of its own, because newer versions of macOS make
//! an alert's own text narrow and let it scroll, which would hide the end of a command.

use std::cell::Cell;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{
    NSAlert, NSAlertSecondButtonReturn, NSAlertStyle, NSButton, NSFont, NSFontWeightRegular,
    NSModalResponse, NSModalResponseCancel, NSTextField, NSWindow,
};
use objc2_foundation::{NSRect, NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer};
use tauri::{AppHandle, Manager};

use super::{Question, Words};

/// How often the sheet looks whether the run was stopped, in seconds.
const LOOK: f64 = 0.2;

pub fn open(app: &AppHandle, words: Words, text: String, question: Question) {
    let window = app.get_webview_window("main");
    // A sheet that could not open drops the question, which is a no.
    let _ = app.run_on_main_thread(move || {
        let pointer = window.as_ref().and_then(|window| window.ns_window().ok());
        // SAFETY: Tauri's pointer is the live NSWindow of `window`, and this runs on the main thread.
        let parent = pointer.and_then(|at| unsafe { Retained::retain(at.cast::<NSWindow>()) });
        if let (Some(parent), Some(main_thread)) = (parent, MainThreadMarker::new()) {
            show(&parent, &words, &text, question, main_thread);
        }
    });
}

fn show(
    parent: &Retained<NSWindow>,
    words: &Words,
    text: &str,
    question: Question,
    main_thread: MainThreadMarker,
) {
    // A sheet on a window that is hidden or in the Dock would wait where nobody sees it.
    if parent.isMiniaturized() {
        parent.deminiaturize(None);
    } else if !parent.isVisible() {
        parent.makeKeyAndOrderFront(None);
    }
    let alert = alert(words, text, main_thread);
    let asked = Rc::new(Cell::new(Some(question)));
    let look = {
        let (alert, parent, asked) = (alert.clone(), parent.clone(), Rc::clone(&asked));
        RcBlock::new(move |_: NonNull<NSTimer>| {
            let question = asked.take();
            if question.as_ref().is_none_or(Question::is_given_up) {
                parent.endSheet_returnCode(&alert.window(), NSModalResponseCancel);
            } else {
                asked.set(question);
            }
        })
    };
    // SAFETY: the timer is made, run and ended on the main thread, where its block touches the sheet.
    let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(LOOK, true, &look) };
    // SAFETY: the mode is a constant that Foundation exports.
    unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
    let answered = RcBlock::new(move |pressed: NSModalResponse| {
        timer.invalidate();
        // Everything but the second button is a no, and so is closing the sheet in any other way.
        if let Some(question) = asked.take()
            && pressed == NSAlertSecondButtonReturn
        {
            question.yes();
        }
    });
    alert.beginSheetModalForWindow_completionHandler(parent, Some(&answered));
}

/// The alert with `text` in a fixed-width font. Its rows are laid out already, and the label is as large as they are.
fn alert(words: &Words, text: &str, main_thread: MainThreadMarker) -> Retained<NSAlert> {
    let alert = NSAlert::new(main_thread);
    alert.setAlertStyle(NSAlertStyle::Warning);
    alert.setMessageText(&NSString::from_str(words.question));
    // macOS gives a button named Cancel the Escape key instead of Enter, so Enter is set by hand.
    let cancel = alert.addButtonWithTitle(&NSString::from_str(words.cancel));
    cancel.setKeyEquivalent(&NSString::from_str("\r"));
    let run = alert.addButtonWithTitle(&NSString::from_str(words.run));
    run.setKeyEquivalent(&NSString::from_str(""));
    let label = NSTextField::labelWithString(&NSString::from_str(text), main_thread);
    label.setMaximumNumberOfLines(0);
    // SAFETY: the weight is a constant that AppKit exports.
    let regular = unsafe { NSFontWeightRegular };
    let font = NSFont::monospacedSystemFontOfSize_weight(NSFont::smallSystemFontSize(), regular);
    label.setFont(Some(&font));
    label.sizeToFit();
    label.addSubview(&escape(&cancel, main_thread));
    alert.setAccessoryView(Some(&label));
    alert.layout();
    alert.window().setInitialFirstResponder(Some(&cancel));
    alert
}

/// A button that nobody sees and that presses `cancel` on Escape, because a button can have only one key.
fn escape(cancel: &NSButton, main_thread: MainThreadMarker) -> Retained<NSButton> {
    let press = Some(sel!(performClick:));
    // SAFETY: `cancel` is a button and takes this message. Both are in the same alert, so it outlives the sender.
    let button = unsafe {
        NSButton::buttonWithTitle_target_action(&NSString::new(), Some(cancel), press, main_thread)
    };
    button.setKeyEquivalent(&NSString::from_str("\u{1b}"));
    // Without a size no click can land on it.
    button.setFrame(NSRect::ZERO);
    button.setTransparent(true);
    button.setRefusesFirstResponder(true);
    button
}
