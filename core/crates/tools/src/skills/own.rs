//! Opening one of the user's own skills in the editor and saving it. Only the description and the body change;
//! everything else in the file stays as it was written.

use std::ops::Range;

use super::*;
use crate::files::write_whole;

/// The largest SKILL.md the editor writes.
pub const MAX_SKILL_BYTES: usize = 64 * 1024;

/// A skill as the editor shows it. `text` is the file as it was opened, which a save hands back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkillText {
    pub description: String,
    pub body: String,
    pub text: String,
}

/// The skill `id` in the user's folder `root`, whole: the cap on a body is for the model.
pub fn open_own(root: &Path, id: &str) -> Result<SkillText, SkillError> {
    let (_, text) = read_own(root, id)?;
    let parts = Parts::of(&text).ok_or(SkillError::Unparsed)?;
    Ok(SkillText {
        description: parts.description,
        body: text[parts.body].to_owned(),
        text,
    })
}

/// Saves the description and the body into a skill opened as `opened`. A file that has changed since is left alone.
pub fn save_own(
    root: &Path,
    id: &str,
    description: &str,
    body: &str,
    opened: &str,
) -> Result<(), SkillError> {
    let (file, text) = read_own(root, id)?;
    if text != opened {
        return Err(SkillError::Changed);
    }
    let edited = edit(&text, description, body).ok_or(SkillError::Unparsed)?;
    if edited == text {
        return Ok(());
    }
    if edited.len() > MAX_SKILL_BYTES && edited.len() > text.len() {
        return Err(SkillError::TooLarge);
    }
    write_whole(&file, edited.as_bytes())
        .map_err(|error| SkillError::Io(node_message(&error, &file)))
}

fn read_own(root: &Path, id: &str) -> Result<(PathBuf, String), SkillError> {
    let skill = list_in(Some(root), Source::User, &HashMap::new())
        .into_iter()
        .find(|skill| skill.id == id)
        .ok_or_else(|| SkillError::NotFound(id.to_owned()))?;
    let failed = |error: io::Error| SkillError::Io(node_message(&error, &skill.path));
    let file = skill_file(&skill.path)
        .map_err(failed)?
        .ok_or(SkillError::Unparsed)?;
    let text = String::from_utf8(fs::read(&file).map_err(failed)?)
        .map_err(|_| SkillError::NotText(SKILL_FILE.to_owned()))?;
    Ok((file, text))
}

/// Where the editable parts sit in a skill's text.
struct Parts {
    /// The description's lines, without the last line break.
    described: Range<usize>,
    description: String,
    /// The quote character around the description, if it has one.
    quote: Option<char>,
    /// The body without the blank space around it.
    body: Range<usize>,
}

impl Parts {
    fn of(text: &str) -> Option<Self> {
        let source = text.strip_prefix('\u{feff}').unwrap_or(text);
        let (block, after) = split_front_matter(source)?;
        let block_start = text.find('\n')? + 1;

        let mut at = block_start;
        let lines: Vec<(usize, &str)> = block
            .split_inclusive('\n')
            .map(|line| {
                let start = at;
                at += line.len();
                (start, line)
            })
            .collect();
        // The last one counts, as in `read_fields`.
        let (first, raw) = lines
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, (_, line))| {
                let (key, raw) = line.split_once(':')?;
                let named = draggy_js::trim(key).to_lowercase() == "description";
                (named && !line.starts_with(draggy_js::is_space)).then_some((index, raw))
            })?;
        let below: Vec<&str> = lines[first + 1..]
            .iter()
            .map(|(_, line)| *line)
            .take_while(|line| line.starts_with(draggy_js::is_space))
            .collect();
        let filled = below
            .iter()
            .rposition(|line| !draggy_js::trim(line).is_empty())
            .map_or(0, |last| last + 1);
        let (last_start, last_line) = lines[first + filled];

        let raw = draggy_js::trim(raw);
        let mut value = if BLOCK_STYLES.contains(&raw) { "" } else { raw }.to_owned();
        for line in &below[..filled] {
            value = format!("{value} {}", draggy_js::trim(line));
        }
        let value = collapse_spaces(draggy_js::trim(&value));
        let quote = value
            .chars()
            .next()
            .filter(|c| value.len() > 1 && matches!(c, '"' | '\'') && value.ends_with(*c));

        let body = draggy_js::trim(after);
        let body_start = text.len() - after.len() + after.find(body)?;
        Some(Self {
            described: lines[first].0..last_start + last_line.trim_end_matches(['\r', '\n']).len(),
            description: if BLOCK_STYLES.contains(&raw) {
                value
            } else {
                strip_quotes(&value).to_owned()
            },
            quote,
            body: body_start..body_start + body.len(),
        })
    }
}

/// The text with a new description and body. A part that was not changed keeps its bytes.
fn edit(text: &str, description: &str, body: &str) -> Option<String> {
    let parts = Parts::of(text)?;
    let newline = if text[..text.find('\n')?].ends_with('\r') {
        "\r\n"
    } else {
        "\n"
    };

    let mut out = text[..parts.described.start].to_owned();
    let description = collapse_spaces(draggy_js::trim(description));
    if description == parts.description {
        out.push_str(&text[parts.described.clone()]);
    } else {
        let count = |text: &str, quote: char| text.matches(quote).count();
        // The quotes stay while the text inside has as many of them as before, so what was escaped still is.
        let line = match parts.quote {
            Some(quote) if count(&description, quote) == count(&parts.description, quote) => {
                format!("description: {quote}{description}{quote}")
            }
            _ => description_line(&description, newline),
        };
        out.push_str(&line);
    }
    out.push_str(&text[parts.described.end..parts.body.start]);

    // A text box gives plain line breaks back, whatever the file uses.
    let body = draggy_js::trim(body).replace("\r\n", "\n");
    let old = &text[parts.body.clone()];
    if body == old.replace("\r\n", "\n") {
        out.push_str(old);
    } else {
        if old.is_empty() {
            out.push_str(if out.ends_with('\n') { "" } else { newline });
            out.push_str(newline);
        }
        out.push_str(&body.replace('\n', newline));
        out.push_str(if parts.body.end == text.len() {
            newline
        } else {
            ""
        });
    }
    out.push_str(&text[parts.body.end..]);
    Some(out)
}

/// The front matter line for a one-line description. One that YAML would misread goes into a block.
pub fn description_line(description: &str, newline: &str) -> String {
    let plain = description.starts_with(char::is_alphanumeric)
        && !description.ends_with([':', '"', '\''])
        && !description.contains(": ")
        && !description.contains(" #");
    if plain {
        format!("description: {description}")
    } else {
        format!("description: >-{newline}  {description}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "---\nname: Our Invoices\ndescription: How we write an invoice.\nlicense: MIT\nmetadata:\n  description: nested\nallowed-tools: Read, Grep\ndisable-model-invocation: true\n---\n\n# Steps\n1. The date first.\n";

    fn folder_with(text: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().expect("tempdir");
        let file = root.path().join("invoices").join(SKILL_FILE);
        fs::create_dir_all(file.parent().expect("folder")).expect("folder");
        fs::write(&file, text).expect("file");
        (root, file)
    }

    #[test]
    fn a_long_skill_is_opened_and_saved_whole() {
        let body = format!("{}The end.", "A line of the skill.\n".repeat(2_000));
        let (root, file) = folder_with(FILE.replace("1. The date first.", &body).as_bytes());

        let opened = open_own(root.path(), "invoices").expect("opened");
        assert!(
            opened.body.ends_with("The end."),
            "cut at {}",
            opened.body.len()
        );
        save_own(
            root.path(),
            "invoices",
            "Our invoices.",
            &opened.body,
            &opened.text,
        )
        .expect("saved");

        let now = fs::read_to_string(&file).expect("file");
        assert_eq!(
            now,
            opened
                .text
                .replace("How we write an invoice.", "Our invoices.")
        );
    }

    #[test]
    fn only_the_description_and_the_body_change() {
        let now = edit(
            FILE,
            "Our\n invoices.",
            "\n# Steps\n1. The number first.\n\n",
        )
        .expect("edited");
        assert_eq!(
            now,
            FILE.replace("How we write an invoice.", "Our invoices.")
                .replace("The date first.", "The number first.")
        );
        assert!(parse_skill(&now).expect("parses").disable_model_invocation);
    }

    #[test]
    fn a_save_without_a_change_keeps_every_byte() {
        for text in [
            FILE.to_owned(),
            format!("\u{feff}{}", FILE.replace('\n', "\r\n")),
            FILE.replace("How we", ">\n  How we\n\n  really"),
            FILE.replace("How we write", "|\n  How we\n  write"),
            FILE.replace("an invoice.", "an\n  invoice."),
            "---\nname: a\ndescription: 'b'\n---".to_owned(),
            "---\nname: a\ndescription: b\n---\n    indented\n  \n".to_owned(),
        ] {
            let parts = Parts::of(&text).expect("parts");
            let from_a_text_box = text[parts.body].replace("\r\n", "\n");
            assert_eq!(
                edit(&text, &parts.description, &from_a_text_box).as_ref(),
                Some(&text)
            );
        }
    }

    #[test]
    fn a_description_over_several_lines_is_shown_and_replaced_whole() {
        for written in [
            "How we write\n  an invoice.",
            ">-\n  How we write\n  an invoice.\n",
            "\"How we write\n  an invoice.\"",
        ] {
            let text = FILE.replace("How we write an invoice.", written);
            let parts = Parts::of(&text).expect("parts");
            assert_eq!(parts.description, "How we write an invoice.");
            let now = edit(&text, "Our invoices.", "Body").expect("edited");
            assert!(!now.contains("an invoice."), "{now}");
            assert!(
                now.contains("license: MIT\nmetadata:\n  description: nested\n"),
                "{now}"
            );
            assert_eq!(
                parse_skill(&now).expect("parses").description,
                "Our invoices."
            );
        }
    }

    #[test]
    fn a_description_longer_than_the_prompt_takes_is_not_cut() {
        let long = "word ".repeat(400) + "end";
        let parts = Parts::of(&FILE.replace("How we write an invoice.", &long)).expect("parts");
        assert_eq!(parts.description, long);
    }

    #[test]
    fn any_description_reads_back_as_it_was_typed() {
        for typed in [
            "Use when: billing",
            "\"Quoted\" words",
            "ends in \"quotes\"",
            "a # b",
            "- a dash",
            ">",
            "Счета",
        ] {
            for text in [
                FILE.to_owned(),
                FILE.replace("How we write an invoice.", "\"Say \\\"hi\\\"\""),
            ] {
                let now = edit(&text, typed, "Body").expect("edited");
                assert_eq!(Parts::of(&now).expect("parts").description, typed, "{now}");
                assert_eq!(
                    parse_skill(&now).expect("parses").description,
                    typed,
                    "{now}"
                );
            }
        }
    }

    #[test]
    fn a_quoted_description_stays_quoted() {
        let text = FILE.replace("How we write an invoice.", "\"Say \\\"hi\\\": now\"");
        let now = edit(&text, "Say \\\"hi\\\": later", "Body").expect("edited");
        assert!(
            now.contains("\ndescription: \"Say \\\"hi\\\": later\"\n"),
            "{now}"
        );
    }

    #[test]
    fn windows_line_breaks_stay_and_an_empty_body_can_be_filled() {
        let text = FILE.replace('\n', "\r\n");
        let now = edit(&text, "Our invoices.", "One\nTwo").expect("edited");
        assert_eq!(now.matches('\n').count(), now.matches("\r\n").count());
        assert!(now.ends_with("---\r\n\r\nOne\r\nTwo\r\n"), "{now:?}");

        let now = edit("---\nname: a\ndescription: b\n---", "b", "Body").expect("edited");
        assert_eq!(now, "---\nname: a\ndescription: b\n---\n\nBody\n");
    }

    #[test]
    fn a_file_that_changed_since_it_was_opened_is_left_alone() {
        let (root, file) = folder_with(FILE.as_bytes());
        let opened = open_own(root.path(), "invoices").expect("opened");
        let theirs = FILE.replace("date", "customer");
        fs::write(&file, &theirs).expect("changed");

        let saved = save_own(root.path(), "invoices", "Mine.", "Mine", &opened.text);
        assert_eq!(saved, Err(SkillError::Changed));
        assert_eq!(fs::read_to_string(&file).expect("file"), theirs);
    }

    #[test]
    fn a_folder_name_no_new_skill_could_have_is_saved_too() {
        let (root, file) = folder_with(FILE.as_bytes());
        let folder = root.path().join("My Skill");
        fs::rename(file.parent().expect("folder"), &folder).expect("renamed");
        save_own(root.path(), "My Skill", "Ours.", "Body", FILE).expect("saved");
        let now = fs::read_to_string(folder.join(SKILL_FILE)).expect("file");
        assert!(
            now.starts_with("---\nname: Our Invoices\ndescription: Ours.\n"),
            "{now}"
        );
    }

    #[test]
    fn a_skill_that_is_not_text_or_not_there_is_not_opened() {
        let (root, _) = folder_with(b"---\nname: a\ndescription: caf\xe9\n---\n\nBody\n");
        assert_eq!(
            open_own(root.path(), "invoices"),
            Err(SkillError::NotText(SKILL_FILE.to_owned()))
        );
        for id in ["nope", "..", "", "../invoices"] {
            assert_eq!(
                open_own(root.path(), id),
                Err(SkillError::NotFound(id.to_owned()))
            );
        }
    }

    #[test]
    fn a_skill_may_shrink_past_the_size_cap_but_not_grow_past_it() {
        let (root, _) = folder_with(FILE.as_bytes());
        let big = "x".repeat(MAX_SKILL_BYTES);
        assert_eq!(
            save_own(root.path(), "invoices", "d", &big, FILE),
            Err(SkillError::TooLarge)
        );
        let text = FILE.replace("# Steps", &(big + "yy"));
        let (root, _) = folder_with(text.as_bytes());
        save_own(
            root.path(),
            "invoices",
            "d",
            &"x".repeat(MAX_SKILL_BYTES),
            &text,
        )
        .expect("saved");
    }
}
