//! The dialog in GTK. It leaves every click to Draggy's window, so that Stop can be pressed while it is open.

use gtk::prelude::*;
use tauri::{AppHandle, Manager};

use super::{Question, Words};

pub fn open(app: &AppHandle, words: Words, text: String, mut question: Question) {
    let window = app.get_webview_window("main");
    // A dialog that could not open drops the question, which is a no.
    let _ = app.run_on_main_thread(move || {
        let Some(parent) = window.and_then(|window| window.gtk_window().ok()) else {
            return;
        };
        let dialog = dialog(Some(&parent), &words, &text);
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

/// The dialog with `text` in a fixed-width font. Its rows are laid out already, so the label must not wrap them.
fn dialog(
    parent: Option<&gtk::ApplicationWindow>,
    words: &Words,
    text: &str,
) -> gtk::MessageDialog {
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
    let font = gtk::CssProvider::new();
    // Without the style the letters have other widths, and the widest rows make the dialog wider.
    let _ = font.load_from_data(b"label { font-family: monospace; }");
    command
        .style_context()
        .add_provider(&font, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    command.show();
    if let Ok(area) = dialog.message_area().downcast::<gtk::Container>() {
        area.add(&command);
    }
    dialog.add_button(words.run, gtk::ResponseType::Ok);
    let no = dialog.add_button(words.cancel, gtk::ResponseType::Cancel);
    // It can open while the user types in the chat, so Enter and the space bar must not press Run.
    dialog.set_default_response(gtk::ResponseType::Cancel);
    no.grab_focus();
    dialog
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use draggy_tools::elevated_dialog::shown;

    use super::super::words;
    use super::*;

    /// A 1080p screen at 200 % has room for 960 x 540. The system's own bar and the title bar take up to 80 of that.
    #[test]
    #[ignore = "needs a display"]
    fn the_longest_command_and_both_buttons_fit_on_a_small_screen() {
        gtk::init().expect("a display");
        for language in ["en", "fr", "es", "ru"] {
            for text in ["x", "W", "日", "Щ", "\u{fdfd}", "e\u{301}", "id\n"] {
                let words = words(language);
                let fits = |count: usize| {
                    shown(words.folder, Path::new("/w"), text.repeat(count).trim()).ok()
                };
                let longest = (1..900).rev().find_map(fits).expect("a short one fits");
                let dialog = dialog(None, &words, &longest);
                let (width, height) = (dialog.preferred_width().1, dialog.preferred_height().1);
                assert!(
                    width <= 960 && height <= 460,
                    "{width} x {height} for {text:?}"
                );
            }
        }
    }
}
