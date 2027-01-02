//! What Draggy's own dialog shows of a command before it runs as administrator. Nothing of it may be hidden, moved off
//! the screen or mistaken for something else.

use std::path::Path;

use unicode_normalization::char::is_combining_mark;

/// The most lines a command may have.
const MAX_LINES: usize = 20;
/// The most rows the folder and the command may take together once the dialog wraps them, and how wide a row is.
const MAX_ROWS: usize = 30;
const ROW_WIDTH: usize = 60;
/// The most spaces in a row, since a long run of them wraps into empty rows.
const MAX_SPACES: usize = 40;
/// The most accents on one letter, since a pile of them covers the rows around it.
const MAX_MARKS: usize = 2;

/// The folder and the command as the dialog shows them.
#[derive(Debug, PartialEq, Eq)]
pub struct Shown {
    pub folder: String,
    pub command: String,
}

/// The command is one that the dialog cannot show whole.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error(
    "The user could not see all of that command before it runs as administrator. Split it into shorter ones, \
     with at most 20 lines and no long runs of spaces."
)]
pub struct NotShowable;

/// The texts for the dialog, or a refusal when they do not surely fit on the screen.
pub fn shown(folder: &Path, command: &str) -> Result<Shown, NotShowable> {
    let command = visible(command);
    let folder = visible(&folder.display().to_string()).replace('\n', r"\u{a}");
    let rows = rows(&folder) + rows(&command);
    if command.split('\n').count() > MAX_LINES
        || rows > MAX_ROWS
        || has_gap(&folder)
        || has_gap(&command)
    {
        return Err(NotShowable);
    }
    Ok(Shown { folder, command })
}

/// How many rows `text` takes in the dialog, which moves a word that does not fit to the next row.
fn rows(text: &str) -> usize {
    text.split('\n').map(rows_of_line).sum()
}

fn rows_of_line(line: &str) -> usize {
    let (mut rows, mut used) = (1, 0);
    for word in line.split_inclusive(' ') {
        let width = width(word);
        if used > 0 && used + width > ROW_WIDTH {
            rows += 1;
            used = 0;
        }
        used += width;
        // A word wider than a row goes on in the rows after it.
        rows += used.saturating_sub(1) / ROW_WIDTH;
        used = used.saturating_sub(1) % ROW_WIDTH + 1;
    }
    rows
}

/// Letters from Hangul Jamo on, such as Chinese ones, count as two wide.
fn width(word: &str) -> usize {
    word.chars()
        .map(|ch| if ch >= '\u{1100}' { 2 } else { 1 })
        .sum()
}

fn has_gap(text: &str) -> bool {
    text.split(|ch| ch != ' ').any(|gap| gap.len() > MAX_SPACES)
}

/// `text` with each character that would hide, reorder or cover it, or pass for a space, written as its number.
pub(crate) fn visible(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    let mut marks = 0;
    for ch in text.chars() {
        marks = if is_combining_mark(ch) { marks + 1 } else { 0 };
        let blank = ch.is_whitespace() && !matches!(ch, ' ' | '\n');
        if hides(ch) || blank || marks > MAX_MARKS || (ch.is_control() && ch != '\n') {
            shown.push_str(&format!("\\u{{{:x}}}", u32::from(ch)));
        } else {
            shown.push(ch);
        }
    }
    shown
}

/// The characters Unicode says to draw nothing for, those that turn the reading direction, and the empty Braille cell.
fn hides(ch: char) -> bool {
    matches!(ch,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}'
        | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}'
        | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(text: &str) -> Result<String, NotShowable> {
        shown(Path::new("/work"), text).map(|shown| shown.command)
    }

    #[test]
    fn a_command_is_shown_as_it_is_written() {
        let text = "echo a\necho é 日本";
        assert_eq!(command(text).as_deref(), Ok(text));
    }

    #[test]
    fn what_would_hide_text_is_written_as_a_number() {
        assert_eq!(
            command("ls\r\u{202e}rm\u{200b} \u{1b}[8m\u{2800}").as_deref(),
            Ok(r"ls\u{d}\u{202e}rm\u{200b} \u{1b}[8m\u{2800}")
        );
        assert_eq!(
            command("a\u{34f}b\u{fe00}c\u{fe0f}d\u{e0100}").as_deref(),
            Ok(r"a\u{34f}b\u{fe00}c\u{fe0f}d\u{e0100}")
        );
    }

    #[test]
    fn a_command_cannot_be_pushed_off_the_screen_by_lines() {
        let after = |breaks: usize| format!("echo ok{}rm -rf build", "\n".repeat(breaks));
        assert!(command(&after(MAX_LINES - 1)).is_ok());
        assert_eq!(command(&after(MAX_LINES)), Err(NotShowable));
        assert_eq!(command(&after(300)), Err(NotShowable));
    }

    #[test]
    fn a_command_cannot_be_pushed_off_the_screen_by_spaces() {
        let after = |count: usize| format!("echo ok{};rm -rf build", " ".repeat(count));
        assert!(command(&after(MAX_SPACES)).is_ok());
        assert_eq!(command(&after(MAX_SPACES + 1)), Err(NotShowable));
    }

    #[test]
    fn what_only_looks_like_a_space_is_written_as_a_number() {
        assert_eq!(
            command("rm a\u{a0}b\u{2003}c\u{3000}d\te").as_deref(),
            Ok(r"rm a\u{a0}b\u{2003}c\u{3000}d\u{9}e")
        );
    }

    #[test]
    fn nothing_that_unicode_draws_as_nothing_is_left_out() {
        for ch in [
            '\u{17b4}',
            '\u{180b}',
            '\u{fff9}',
            '\u{1d173}',
            '\u{e0080}',
            '\u{e0fff}',
        ] {
            let number = format!("a\\u{{{:x}}}b", u32::from(ch));
            assert_eq!(command(&format!("a{ch}b")), Ok(number));
        }
    }

    #[test]
    fn accents_cannot_pile_up_over_the_text_around_them() {
        let accented = "echo e\u{301} e\u{302}\u{301}";
        assert_eq!(command(accented).as_deref(), Ok(accented));
        assert_eq!(
            command("e\u{301}\u{301}\u{301}x").as_deref(),
            Ok("e\u{301}\u{301}\\u{301}x")
        );
    }

    #[test]
    fn a_command_cannot_be_pushed_off_the_screen_by_wrapping() {
        let rows = |count: usize| "x".repeat(count * ROW_WIDTH);
        assert!(command(&rows(MAX_ROWS - 1)).is_ok());
        assert_eq!(command(&rows(MAX_ROWS)), Err(NotShowable));
        assert_eq!(command(&"日".repeat(1_000)), Err(NotShowable));
        // Two of these words do not fit in one row, so each takes a row of its own.
        let words = |count: usize| vec!["x".repeat(ROW_WIDTH / 2 + 1); count].join(" ");
        assert!(command(&words(MAX_ROWS - 1)).is_ok());
        assert_eq!(command(&words(MAX_ROWS)), Err(NotShowable));
    }

    #[test]
    fn a_folder_stays_on_its_own_line() {
        let folder = Path::new("/work/a\nCommand: ls");
        let shown = shown(folder, "id").expect("fits");
        assert_eq!(shown.folder, r"/work/a\u{a}Command: ls");
        let long = "x".repeat(MAX_ROWS * ROW_WIDTH);
        assert_eq!(super::shown(Path::new(&long), "id"), Err(NotShowable));
    }
}
