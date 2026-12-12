//! Swaps a page already worked into notes for a short receipt in the model's messages, so a long run keeps
//! its context flat, as `receipts.ts` does. Only the wire copy changes; the steps the screen draws do not.

use crate::normalize::clip_ellipsis;
use crate::types::ResearchRun;

/// Where the run-state footer starts in a research tool result.
const FOOTER: &str = "\n\nRESEARCH: ";
const PAGE_PREFIX: &str = "TOOL RESULT (read_url):\nSource id: ";

/// A message on the wire, whatever type the caller keeps messages in.
pub trait WireEntry {
    fn role(&self) -> &str;
    fn content(&self) -> &str;
    fn set_content(&mut self, content: String);
}

/// A borrowed message, for callers whose message type cannot implement [`WireEntry`] itself.
pub struct WireMessageRef<'a> {
    pub role: &'a str,
    pub content: &'a mut String,
}

impl WireEntry for WireMessageRef<'_> {
    fn role(&self) -> &str {
        self.role
    }

    fn content(&self) -> &str {
        self.content
    }

    fn set_content(&mut self, content: String) {
        *self.content = content;
    }
}

/// The `s3` of a read_url result that opens `Source id: s3.`.
fn page_source_id(content: &str) -> Option<&str> {
    let rest = content.strip_prefix(PAGE_PREFIX)?;
    let digits = rest
        .strip_prefix('s')?
        .bytes()
        .take_while(u8::is_ascii_digit)
        .count();
    (digits > 0 && rest[1 + digits..].starts_with('.')).then(|| &rest[..1 + digits])
}

/// The receipt for a read_url result, or `None` while no note rests on that page.
pub fn receipt_for(run: &ResearchRun, content: &str) -> Option<String> {
    let id = page_source_id(content)?;
    let source = run.sources.iter().find(|entry| entry.id == id)?;
    let notes: Vec<String> = run
        .notes
        .iter()
        .filter(|note| note.source_id == id)
        .map(|note| format!("{} {}", note.id, clip_ellipsis(&note.claim, 100)))
        .collect();
    if notes.is_empty() {
        return None;
    }
    Some(
        [
            "TOOL RESULT (read_url): Receipt. The page text was dropped to save space; search_notes has the quotes.".to_owned(),
            format!("Title: {}", source.title),
            format!("URL: {}", source.url),
            format!("Source id: {id}"),
            format!("Notes taken: {}", notes.join("; ")),
        ]
        .join("\n"),
    )
}

/// Replaces read_url results in place. Returns how many were swapped.
pub fn apply_receipts<W: WireEntry>(wire: &mut [W], run: &ResearchRun) -> usize {
    let mut swapped = 0;
    for entry in wire.iter_mut() {
        if entry.role() != "tool" && entry.role() != "user" {
            continue;
        }
        if let Some(receipt) = receipt_for(run, entry.content()) {
            entry.set_content(receipt);
            swapped += 1;
        }
    }
    swapped
}

/// Text-mode tool results come back as user messages, so those are told apart by their opening.
fn is_result<W: WireEntry>(entry: &W) -> bool {
    entry.role() == "tool" || (entry.role() == "user" && entry.content().starts_with("TOOL RESULT"))
}

/// `text` without its run-state footer, which is stale as soon as the next result arrives.
pub fn without_footer(text: &str) -> &str {
    text.rfind(FOOTER).map_or(text, |start| &text[..start])
}

/// Every research result ends with the whole run state, and only the newest is current. Older copies are
/// cut, so seven add_note calls do not carry seven copies of the notes list. Returns how many.
pub fn drop_stale_footers<W: WireEntry>(wire: &mut [W]) -> usize {
    let Some(newest) = wire
        .iter()
        .rposition(|entry| is_result(entry) && entry.content().contains(FOOTER))
    else {
        return 0;
    };
    let mut cut = 0;
    for entry in &mut wire[..newest] {
        if !is_result(entry) {
            continue;
        }
        if let Some(start) = entry.content().rfind(FOOTER) {
            let kept = entry.content()[..start].to_owned();
            entry.set_content(kept);
            cut += 1;
        }
    }
    cut
}

/// The system prompt line for a chat that holds a finished run, as `command.ts` words it.
pub fn follow_up_instruction() -> &'static str {
    "This chat holds a finished research run. For a follow-up question, call search_notes first: it looks through that run's notes and saved pages. Search the web only when the notes do not cover it."
}
