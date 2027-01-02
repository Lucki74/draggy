//! The dialog in GTK. It leaves every click to Draggy's window, so that Stop can be pressed while it is open.

use gtk::prelude::*;
use tauri::{AppHandle, Manager};

use super::{Question, Words};

/// What the system's own bar and the title bar, and a dock at the side, take of a screen.
const BARS: (i32, i32) = (72, 80);
/// The smallest screen the dialog is made for: 1080p at 200 %.
const SMALL_SCREEN: (i32, i32) = (960, 540);
/// The sizes of the text that are tried, the largest first. GNOME lets people make all text three times as large.
const TEXT_SIZES: [f64; 9] = [1.0, 0.9, 0.8, 0.7, 0.6, 0.5, 0.4, 0.3, 0.25];

pub fn open(app: &AppHandle, words: Words, text: String, mut question: Question) {
    let window = app.get_webview_window("main");
    // A dialog that could not open drops the question, which is a no.
    let _ = app.run_on_main_thread(move || {
        let Some(parent) = window.and_then(|window| window.gtk_window().ok()) else {
            return;
        };
        // None of the command may be off the screen, so a dialog that cannot fit is not opened.
        let Some(dialog) = dialog(Some(&parent), &words, &text, screen(&parent)) else {
            return;
        };
        gtk::glib::MainContext::default().spawn_local(async move {
            let yes = tokio::select! {
                biased;
                () = question.given_up() => false,
                pressed = dialog.run_future() => pressed == gtk::ResponseType::Ok,
            };
            // SAFETY: nothing uses the dialog after this.
            unsafe { dialog.destroy() };
            if yes {
                question.yes();
            }
        });
    });
}

fn style(widget: &impl IsA<gtk::Widget>, css: &str) {
    let style = gtk::CssProvider::new();
    let _ = style.load_from_data(css.as_bytes());
    widget
        .style_context()
        .add_provider(&style, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

/// The width and height of the screen that `window` is on.
fn screen(window: &gtk::ApplicationWindow) -> (i32, i32) {
    let monitor = window
        .window()
        .and_then(|window| window.display().monitor_at_window(&window));
    monitor.map_or(SMALL_SCREEN, |monitor| {
        let area = monitor.geometry();
        (area.width(), area.height())
    })
}

/// The dialog with `text` in a fixed-width font. Its rows are laid out already, so the label must not wrap them. The
/// letters get smaller when the dialog would not fit on `screen`, and it is None when even the smallest do not fit.
fn dialog(
    parent: Option<&gtk::ApplicationWindow>,
    words: &Words,
    text: &str,
    screen: (i32, i32),
) -> Option<gtk::MessageDialog> {
    let dialog = gtk::MessageDialog::new(
        parent,
        gtk::DialogFlags::empty(),
        gtk::MessageType::Warning,
        gtk::ButtonsType::None,
        words.question,
    );
    dialog.set_title("Draggy");
    let command = gtk::Label::new(Some(text));
    command.set_xalign(0.0);
    // Without the style the letters have other widths, and the widest rows make the dialog wider.
    style(&command, "label { font-family: monospace; }");
    command.show();
    let mut labels = Vec::new();
    if let Ok(area) = dialog.message_area().downcast::<gtk::Container>() {
        area.add(&command);
        labels = area.children();
    }
    // The question would stand in the middle over a wide command.
    labels
        .iter()
        .for_each(|label| label.set_halign(gtk::Align::Start));
    let yes = dialog.add_button(words.run, gtk::ResponseType::Ok);
    let no = dialog.add_button(words.cancel, gtk::ResponseType::Cancel);
    // It shows which button the keyboard presses, and the one of the usual theme is a thin grey line.
    let ring = "button:focus { outline: 2px solid; outline-offset: -5px; }";
    style(&yes, ring);
    style(&no, ring);
    // It can open while the user types in the chat, so Enter and the space bar must not press Run.
    dialog.set_default_response(gtk::ResponseType::Cancel);
    no.grab_focus();
    let fits = |size: &f64| {
        let scale = gtk::pango::AttrList::new();
        scale.insert(gtk::pango::AttrFloat::new_scale(*size));
        let texts = labels
            .iter()
            .filter_map(|label| label.downcast_ref::<gtk::Label>());
        texts.for_each(|label| label.set_attributes(Some(&scale)));
        dialog.preferred_width().1 <= screen.0 - BARS.0
            && dialog.preferred_height().1 <= screen.1 - BARS.1
    };
    if TEXT_SIZES.iter().any(fits) {
        return Some(dialog);
    }
    // SAFETY: nothing uses the dialog after this.
    unsafe { dialog.destroy() };
    None
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use draggy_tools::elevated_dialog::shown;

    use super::super::words;
    use super::*;

    /// The usual size of the text, GNOME's Large Text, and the largest that GNOME allows.
    #[test]
    #[ignore = "needs a display and a process of its own"]
    fn the_longest_command_and_both_buttons_fit_on_a_small_screen() {
        gtk::init().expect("a display");
        let settings = gtk::Settings::default().expect("a display");
        for factor in [1.0, 1.25, 3.0] {
            settings.set_gtk_xft_dpi((96.0 * 1024.0 * factor) as i32);
            for language in ["en", "fr", "es", "ru"] {
                for text in ["x", "W", "日", "Щ", "\u{fdfd}", "e\u{301}", "id\n"] {
                    let words = words(language);
                    let fits = |count: usize| {
                        shown(words.folder, Path::new("/w"), text.repeat(count).trim()).ok()
                    };
                    let longest = (1..900).rev().find_map(fits).expect("a short one fits");
                    let dialog = dialog(None, &words, &longest, SMALL_SCREEN);
                    let dialog = dialog.unwrap_or_else(|| {
                        panic!("no size fits for {text:?} in {language} at {factor}")
                    });
                    let (width, height) = (dialog.preferred_width().1, dialog.preferred_height().1);
                    assert!(
                        width <= 888 && height <= 460,
                        "{width} x {height} for {text:?} at {factor}"
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "needs a display and a process of its own"]
    fn the_button_that_the_keyboard_presses_has_a_ring() {
        gtk::init().expect("a display");
        let dialog = dialog(None, &words("en"), "Folder: /w\n\nid", SMALL_SCREEN).expect("fits");
        for answer in [gtk::ResponseType::Ok, gtk::ResponseType::Cancel] {
            let button = dialog.widget_for_response(answer).expect("a button");
            let ring = button
                .style_context()
                .style_property_for_state("outline-width", gtk::StateFlags::FOCUSED);
            assert_eq!(ring.get::<i32>().ok(), Some(2));
        }
    }

    #[test]
    #[ignore = "needs a display and a process of its own"]
    fn a_command_that_cannot_be_seen_whole_is_not_asked_about() {
        gtk::init().expect("a display");
        let text = shown("Folder:", Path::new("/w"), &"x".repeat(800)).expect("fits");
        assert!(dialog(None, &words("en"), &text, (300, 300)).is_none());
    }
}
