//! What Draggy's own dialog shows of a command before it runs as administrator. Nothing of it may be hidden, moved off
//! the screen or mistaken for something else.

use std::path::Path;

/// How many columns a row has. Every dialog is made wide enough for that in its own font.
const ROW_WIDTH: usize = 80;
/// The most rows the folder and the command may take together, so that the buttons stay on a screen 540 pixels high.
const MAX_ROWS: usize = 12;
/// Starts a row that goes on with the one before it, where there is no line break in the command. An arrow in the
/// command itself is written as its number, so none can pretend that.
const GOES_ON: &str = "→ ";
/// The most spaces in a row, since what comes after a long run of them is easily missed.
const MAX_SPACES: usize = 40;
/// The most accents on one letter, since a pile of them covers the rows around it.
const MAX_MARKS: usize = 2;

/// The command is one that the dialog cannot show whole.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error(
    "The user could not see all of that command before it runs as administrator. Split it into shorter ones, each \
     with at most 10 lines of 75 characters and no long runs of spaces. A longer line counts as several. Chinese and \
     other wide letters count twice, and emoji, right-to-left letters and unusual symbols about eight times."
)]
pub struct NotShowable;

/// The folder after its `label`, an empty row and the command, each row as the dialog has to draw it. A refusal when
/// they do not surely fit on the screen.
pub fn shown(label: &str, folder: &Path, command: &str) -> Result<String, NotShowable> {
    let folder = visible(&folder.display().to_string()).replace('\n', r"\u{a}");
    let command = visible(command);
    let mut rows = Vec::new();
    lay_out(&format!("{label} {folder}"), &mut rows);
    rows.push(String::new());
    command
        .split('\n')
        .for_each(|line| lay_out(line, &mut rows));
    // The empty row between the two is not one of theirs.
    if rows.len() > MAX_ROWS + 1 || has_gap(&folder) || has_gap(&command) {
        return Err(NotShowable);
    }
    Ok(rows.join("\n"))
}

/// How many columns the widest row of `text` takes.
pub fn widest(text: &str) -> usize {
    text.split('\n').map(width).max().unwrap_or(0)
}

/// Adds `line` to `rows`. A word that does not fit goes to the next row, and one longer than a row is broken.
fn lay_out(line: &str, rows: &mut Vec<String>) {
    let (mut row, mut used) = (String::new(), 0);
    let mut next = |row: &mut String| {
        rows.push(std::mem::replace(row, GOES_ON.to_owned()));
        width(GOES_ON)
    };
    for word in line.split_inclusive(' ') {
        let room = ROW_WIDTH - width(GOES_ON);
        if used + width(word) > ROW_WIDTH && width(word) <= room {
            used = next(&mut row);
        }
        let mut rest = word;
        while let Some(letter) = rest.chars().next() {
            // Its accents stay with it.
            let after = rest[letter.len_utf8()..].trim_start_matches(is_mark);
            let (whole, after) = rest.split_at(rest.len() - after.len());
            if used + width(whole) > ROW_WIDTH {
                used = next(&mut row);
            }
            row.push_str(whole);
            used += width(whole);
            rest = after;
        }
    }
    rows.push(row);
}

/// The width of a text in which only the arrow of a row that goes on has no width of its own.
fn width(text: &str) -> usize {
    text.chars().map(|ch| columns(ch).unwrap_or(2)).sum()
}

/// The accents that stand over or under a letter and hide nothing of it.
fn is_mark(ch: char) -> bool {
    matches!(ch,
        '\u{300}'..='\u{304}' | '\u{306}'..='\u{30c}' | '\u{31b}' | '\u{323}' | '\u{326}'..='\u{328}')
}

/// The letters and signs wider than 0.8 em in the system fonts of Windows, where letters differ in width. The last
/// ones are Greek and Cyrillic.
const WIDE: &str = "%@MWmw©®¼½¾ÆæŒœŴŵΜЖМФШЩЫЮжмфшщыюЉЊљњ";

/// How many columns a character takes, and None for one whose width or behavior is not known. A column is 0.8 em on
/// Windows and a cell of a fixed-width font elsewhere. An accent counts, since a font without it draws it alone.
fn columns(ch: char) -> Option<usize> {
    Some(match ch {
        _ if WIDE.contains(ch) => 2,
        ' '..='~' => 1,
        _ if is_mark(ch) => 1,
        // Latin with the letters of European languages and Vietnamese, without the soft hyphen.
        '\u{a1}'..='\u{ac}' | '\u{ae}'..='\u{17f}' | 'Ș'..='ț' | 'Ạ'..='ỹ' => 1,
        'Ά' | 'Έ'..='Ί' | 'Ό' | 'Ύ'..='Ρ' | 'Σ'..='ώ' | '\u{400}'..='\u{45f}' => 1,
        // The Cyrillic letters of other languages, dashes, quotes and signs.
        '\u{48a}'..='\u{4ff}' | '–' | '—' | '‘'..='‚' | '“'..='„' => 2,
        '•' | '…' | '€' | '№' | '™' => 2,
        // Chinese characters, kana, Hangul and their punctuation.
        '、'..='〃' | '々' | '〈'..='】' | 'ぁ'..='ゖ' | 'ァ'..='ー' => 2,
        '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '가'..='힣' | '！'..='～' => 2,
        _ => return None,
    })
}

fn has_gap(text: &str) -> bool {
    text.split(|ch| ch != ' ').any(|gap| gap.len() > MAX_SPACES)
}

/// `text` with every character written as its number that might hide, reorder or cover the others or pass for a space.
/// An accent stays only on a letter.
pub(crate) fn visible(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    let (mut letter, mut marks) = (false, 0);
    for ch in text.chars() {
        let mark = is_mark(ch);
        marks = if mark { marks + 1 } else { 0 };
        let stays = if mark {
            letter && marks <= MAX_MARKS
        } else {
            ch == '\n' || columns(ch).is_some()
        };
        if stays {
            shown.push(ch);
        } else {
            shown.push_str(&format!("\\u{{{:x}}}", u32::from(ch)));
        }
        letter = if mark {
            letter && stays
        } else {
            ch.is_alphabetic()
        };
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rows of the command, when the folder is a short one that takes the first row.
    fn command(text: &str) -> Result<String, NotShowable> {
        let shown = shown("Folder:", Path::new("/work"), text)?;
        let rows = shown.strip_prefix("Folder: /work\n\n");
        Ok(rows.expect("the folder comes first").to_owned())
    }

    fn refused(text: &str) -> bool {
        command(text) == Err(NotShowable)
    }

    #[test]
    fn a_command_is_shown_as_it_is_written() {
        for text in [
            "echo a\necho é 日本 한국 カナ",
            "touch 'Žluťoučký kůň' Ελλάδα Ёлка Việt",
            "echo “a” – b… 5 € c",
        ] {
            assert_eq!(command(text).as_deref(), Ok(text));
        }
    }

    #[test]
    fn what_would_hide_text_is_written_as_a_number() {
        assert_eq!(
            command("ls\r\u{202e}rm\u{200b} \u{1b}[8m\u{2800}").as_deref(),
            Ok(r"ls\u{d}\u{202e}rm\u{200b} \u{1b}[8m\u{2800}")
        );
        assert_eq!(
            command("rm a\u{a0}b\u{2003}c\u{3000}d\te\u{3164}").as_deref(),
            Ok(r"rm a\u{a0}b\u{2003}c\u{3000}d\u{9}e\u{3164}")
        );
    }

    #[test]
    fn letters_that_turn_the_reading_direction_are_numbers() {
        assert_eq!(
            command("cat א > ב").as_deref(),
            Ok(r"cat \u{5d0} > \u{5d1}")
        );
        assert_eq!(command("ا=1; rm").as_deref(), Ok(r"\u{627}=1; rm"));
    }

    #[test]
    fn what_has_no_known_width_is_a_number() {
        for ch in [
            '\u{fdfd}',
            '\u{1242b}',
            '😀',
            'ก',
            'क',
            '\u{fe0f}',
            '\u{ad}',
            '\u{e0080}',
            '\u{1100}',
            '\u{fffd}',
        ] {
            let number = format!("a\\u{{{:x}}}b", u32::from(ch));
            assert_eq!(command(&format!("a{ch}b")), Ok(number));
        }
    }

    #[test]
    fn accents_stay_on_letters_and_do_not_pile_up() {
        let accented = "echo e\u{301} e\u{302}\u{301} и\u{306}";
        assert_eq!(command(accented).as_deref(), Ok(accented));
        assert_eq!(
            command("e\u{301}\u{301}\u{301}x").as_deref(),
            Ok("e\u{301}\u{301}\\u{301}x")
        );
        assert_eq!(command("rm ;\u{301}").as_deref(), Ok(r"rm ;\u{301}"));
        // A stroke through the letter would hide it.
        assert_eq!(command("a\u{338}").as_deref(), Ok(r"a\u{338}"));
    }

    #[test]
    fn a_row_that_goes_on_cannot_pass_for_a_new_line() {
        let long = format!("echo {}", "x".repeat(ROW_WIDTH));
        let rows = format!("echo {}\n→ xxxxx", "x".repeat(ROW_WIDTH - 5));
        assert_eq!(command(&long), Ok(rows));
        assert_eq!(
            command("echo a\n→ rm -rf build").as_deref(),
            Ok("echo a\n\\u{2192} rm -rf build")
        );
    }

    #[test]
    fn a_word_that_fits_in_a_row_is_not_broken() {
        let first = "x".repeat(ROW_WIDTH - 5);
        assert_eq!(
            command(&format!("{first} longer word")),
            Ok(format!("{first} \n→ longer word"))
        );
    }

    #[test]
    fn no_row_is_wider_than_the_dialog_and_none_of_the_text_is_lost() {
        for text in [
            "W".repeat(300),
            "日".repeat(300),
            "ab 日本 W".repeat(60),
            "\u{1f600}".repeat(60),
            "e\u{301}\u{323}".repeat(250),
        ] {
            let shown = command(&text).expect("fits");
            assert!(widest(&shown) <= ROW_WIDTH, "{shown}");
            assert_eq!(shown.replace("\n→ ", ""), visible(&text));
        }
    }

    #[test]
    fn a_command_cannot_be_pushed_off_the_screen() {
        // The folder takes the first row.
        let most = MAX_ROWS - 1;
        let lines = |count: usize| vec!["id"; count].join("\n");
        assert!(!refused(&lines(most)));
        assert!(refused(&lines(most + 1)));
        assert!(refused(&format!("echo ok{}rm -rf build", "\n".repeat(300))));
        let room = (ROW_WIDTH - 3) * most + 3;
        assert!(!refused(&"x".repeat(room)));
        assert!(refused(&"x".repeat(room + 1)));
        for wide in ["W", "日", "\u{fdfd}"] {
            assert!(refused(&wide.repeat(room / 2 + 1)), "{wide}");
        }
        // Two of these words do not fit in one row, so each takes a row of its own.
        let words = |count: usize| vec!["x".repeat(ROW_WIDTH / 2); count].join(" ");
        assert!(!refused(&words(most)));
        assert!(refused(&words(most + 1)));
    }

    #[test]
    fn a_command_cannot_be_pushed_aside_by_spaces() {
        let after = |count: usize| format!("echo ok{};rm -rf build", " ".repeat(count));
        assert!(!refused(&after(MAX_SPACES)));
        assert!(refused(&after(MAX_SPACES + 1)));
    }

    #[test]
    fn a_folder_stays_apart_from_the_command() {
        let shown = |folder: &str| shown("Folder:", Path::new(folder), "id");
        assert_eq!(
            shown("/work/a\n\nls").as_deref(),
            Ok("Folder: /work/a\\u{a}\\u{a}ls\n\nid")
        );
        let long = format!("/{}", "x".repeat(ROW_WIDTH));
        assert!(shown(&long).is_ok_and(|text| text.contains("\n→ x")));
        assert_eq!(shown(&long.repeat(MAX_ROWS)), Err(NotShowable));
    }
}
