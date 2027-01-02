//! Splits what a server writes to stdout into JSON-RPC messages. Only the line framing lives here; reading the pipe is the caller's job.

use serde_json::Value;

use crate::js::{trim, utf16_len};
use crate::net::MAX_ANSWER_BYTES;

/// Holds back the tail of a chunk until the newline that completes it arrives.
#[derive(Debug)]
pub struct LineBuffer {
    pending: String,
    /// Bytes of the longest line kept.
    most: usize,
    /// Set while the line being read is too long: its two ends. The rest is dropped as it comes.
    skipping: Option<Overlong>,
    overlong: Option<Overlong>,
}

/// The two ends of a line too long to keep, which is where a message has its id.
#[derive(Debug)]
pub struct Overlong {
    head: Vec<u8>,
    tail: Vec<u8>,
}

impl Overlong {
    /// Bytes kept of each end.
    const KEPT: usize = 256;

    fn of(line: &str) -> Self {
        let line = line.as_bytes();
        let mut ends = Self {
            head: line[..line.len().min(Self::KEPT)].to_vec(),
            tail: Vec::new(),
        };
        ends.add(line);
        ends
    }

    fn add(&mut self, text: &[u8]) {
        self.tail
            .extend_from_slice(&text[text.len().saturating_sub(Self::KEPT)..]);
        let cut = self.tail.len().saturating_sub(Self::KEPT);
        self.tail.drain(..cut);
    }

    /// The message's own id. Each end is read as an object by itself, which fails when the id found there is nested.
    pub fn id(&self) -> Option<Value> {
        let id_of = |object: String| {
            let object: Value = serde_json::from_str(&object).ok()?;
            object.get("id").cloned()
        };
        let (head, tail) = (
            String::from_utf8_lossy(&self.head),
            String::from_utf8_lossy(&self.tail),
        );
        let first = head.find("\"id\"").and_then(|at| {
            let end = at + head[at..].find(',')?;
            id_of(format!("{}}}", &head[..end]))
        });
        first.or_else(|| {
            let at = tail.rfind("\"id\"")?;
            id_of(format!("{{{}", &tail[at..]))
        })
    }
}

impl Default for LineBuffer {
    fn default() -> Self {
        Self::holding(MAX_ANSWER_BYTES)
    }
}

impl LineBuffer {
    /// A buffer for lines of at most `most` bytes.
    pub fn holding(most: usize) -> Self {
        Self {
            pending: String::new(),
            most,
            skipping: None,
            overlong: None,
        }
    }

    /// The lines a chunk completes, without their newlines. A line split across chunks comes out whole, once.
    pub fn push(&mut self, chunk: &str) -> Vec<String> {
        let mut complete = Vec::new();
        let mut rest = chunk;
        // What is pending never holds a newline, so only the chunk is searched. Searching both on every chunk is quadratic for a long line.
        while let Some((end, after)) = rest.split_once('\n') {
            self.hold(end);
            let line = std::mem::take(&mut self.pending);
            match self.skipping.take() {
                Some(ends) => self.overlong = Some(ends),
                None => complete.push(line),
            }
            rest = after;
        }
        self.hold(rest);
        complete
    }

    /// What is left of a line that was too long, once it has ended. It is not among the lines `push` returns.
    pub fn take_overlong(&mut self) -> Option<Overlong> {
        self.overlong.take()
    }

    fn hold(&mut self, text: &str) {
        if let Some(ends) = &mut self.skipping {
            ends.add(text.as_bytes());
            return;
        }
        self.pending.push_str(text);
        if self.pending.len() > self.most {
            self.skipping = Some(Overlong::of(&std::mem::take(&mut self.pending)));
        }
    }
}

/// What one complete line turned out to be.
#[derive(Debug, Clone, PartialEq)]
pub enum Parsed {
    /// Nothing but whitespace.
    Blank,
    /// A JSON value; `bytes` is its trimmed length in UTF-16 units, which is what the log records.
    Message { value: Value, bytes: usize },
    /// Text that is not JSON, such as a server's own logging. Ignored, but its size is logged.
    Junk { bytes: usize },
}

/// Trims a line and reads it as JSON. Servers also write plain text to stdout, so a line that fails to parse is junk, not an error.
pub fn parse_line(raw: &str) -> Parsed {
    let trimmed = trim(raw);
    if trimmed.is_empty() {
        return Parsed::Blank;
    }

    let bytes = utf16_len(trimmed);
    match serde_json::from_str::<Value>(trimmed) {
        Ok(value) => Parsed::Message { value, bytes },
        Err(_) => Parsed::Junk { bytes },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_split_across_chunks_comes_out_once() {
        let mut buffer = LineBuffer::default();
        assert!(buffer.push("{\"id\":1,\"resu").is_empty());
        assert_eq!(
            buffer.push("lt\":2}\n"),
            vec!["{\"id\":1,\"result\":2}".to_owned()]
        );
    }

    #[test]
    fn a_line_over_the_limit_is_dropped_and_the_next_one_is_read() {
        let mut buffer = LineBuffer::holding(4);
        assert_eq!(buffer.push("four\n"), ["four"]);
        assert!(buffer.take_overlong().is_none());

        assert!(buffer.push("fo").is_empty());
        assert!(buffer.push("urs").is_empty());
        assert!(buffer.push("and more").is_empty());
        assert_eq!(buffer.push("rest\nnext\nla"), ["next"]);
        assert!(buffer.take_overlong().is_some());
        assert!(buffer.take_overlong().is_none(), "told once for each line");
        assert_eq!(buffer.push("st\n"), ["last"]);
    }

    #[test]
    fn an_overlong_line_still_says_which_request_it_answers() {
        let filler = "\u{e9}".repeat(600);
        let id_of = |line: String| {
            let mut buffer = LineBuffer::holding(500);
            // Pieces of an odd size, so that both ends come in more than one.
            let mut rest = line.as_str();
            while !rest.is_empty() {
                let mut cut = rest.len().min(37);
                while !rest.is_char_boundary(cut) {
                    cut += 1;
                }
                let (piece, after) = rest.split_at(cut);
                buffer.push(piece);
                rest = after;
            }
            buffer.push("\n");
            buffer.take_overlong().expect("too long").id()
        };
        let text = format!(r#"{{"content":[{{"text":"{filler}","id":9}}]}}"#);
        let first = format!(r#"{{"jsonrpc":"2.0","id":7,"result":{text}}}"#);
        assert_eq!(id_of(first), Some(7.into()));
        let last = format!(r#"{{"result":{text},"jsonrpc":"2.0","id":7}}"#);
        assert_eq!(id_of(last), Some(7.into()));
        let middle = format!(r#"{{"result":{text},"id":7,"jsonrpc":"2.0"}}"#);
        assert_eq!(id_of(middle), Some(7.into()));

        // An id inside the result is not the message's own.
        let nested = format!(r#"{{"result":{{"id":9,"text":"{filler}","more":{{"id":9}}}}}}"#);
        assert_eq!(id_of(nested), None);
        let quoted = format!(r#"{{"result":{{"text":"{filler} \"id\":9}}"}}}}"#);
        assert_eq!(id_of(quoted), None);
        assert_eq!(id_of(filler.clone()), None);
    }

    /// Every line of `text` that ends in a newline, found without any chunking.
    fn whole_text_lines(text: &str) -> Vec<String> {
        text.split_inclusive('\n')
            .filter_map(|line| line.strip_suffix('\n'))
            .map(str::to_owned)
            .collect()
    }

    fn push_all<'text>(
        buffer: &mut LineBuffer,
        chunks: impl IntoIterator<Item = &'text str>,
    ) -> Vec<String> {
        chunks
            .into_iter()
            .flat_map(|chunk| buffer.push(chunk))
            .collect()
    }

    #[test]
    fn an_empty_chunk_changes_nothing() {
        let mut buffer = LineBuffer::default();
        assert!(buffer.push("").is_empty());
        assert!(buffer.push("half").is_empty());
        assert!(buffer.push("").is_empty());
        assert_eq!(buffer.push(" done\n"), ["half done"]);
        assert!(buffer.push("").is_empty());
    }

    #[test]
    fn one_character_at_a_time_gives_the_same_lines() {
        let text = "{\"id\":1}\r\n\n\u{e9}\u{1F600}\nrest";
        let mut buffer = LineBuffer::default();
        let lines = push_all(
            &mut buffer,
            text.split("").filter(|piece| !piece.is_empty()),
        );
        assert_eq!(lines, ["{\"id\":1}\r", "", "\u{e9}\u{1F600}"]);
        assert_eq!(buffer.push("\n"), ["rest"]);
    }

    #[test]
    fn a_carriage_return_stays_on_its_line_when_the_chunk_ends_after_it() {
        let mut buffer = LineBuffer::default();
        assert!(buffer.push("first\r").is_empty());
        assert_eq!(buffer.push("\nsecond\r\n"), ["first\r", "second\r"]);
    }

    #[test]
    fn a_chunk_can_complete_several_lines_and_start_another() {
        let mut buffer = LineBuffer::default();
        assert!(buffer.push("on").is_empty());
        assert_eq!(buffer.push("e\n\ntwo\nthr"), ["one", "", "two"]);
        assert_eq!(buffer.push("ee\n"), ["three"]);
    }

    #[test]
    fn a_chunk_of_newlines_gives_empty_lines() {
        let mut buffer = LineBuffer::default();
        assert_eq!(buffer.push("\n\n\n"), ["", "", ""]);
    }

    #[test]
    fn a_large_line_comes_out_whole() {
        let payload = "0123456789abcdef".repeat(128 * 1024);
        let mut buffer = LineBuffer::default();
        let mut rest = payload.as_str();
        while !rest.is_empty() {
            let (chunk, after) = rest.split_at(rest.len().min(8192));
            assert!(buffer.push(chunk).is_empty());
            rest = after;
        }
        let lines = buffer.push("\nnext");
        assert!(lines == [payload], "the large line changed on the way");
        assert_eq!(buffer.push("\n"), ["next"]);
    }

    #[test]
    fn a_line_the_server_never_finished_is_not_given_out() {
        let mut buffer = LineBuffer::default();
        assert_eq!(buffer.push("{\"id\":1}\n{\"id\":2,\"res"), ["{\"id\":1}"]);
        assert!(buffer.push("ult\":").is_empty());
        assert!(buffer.push("").is_empty());
    }

    #[test]
    fn random_chunks_give_the_same_lines_as_the_whole_text() {
        const PIECES: [&str; 8] = [
            "\n",
            "\r\n",
            "\r",
            "a",
            "{\"id\":1}",
            " ",
            "\u{e9}",
            "\u{1F600}",
        ];
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        let mut random_below = |limit: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % limit as u64) as usize
        };

        for _ in 0..2_000 {
            let text: String = (0..random_below(60))
                .map(|_| PIECES[random_below(PIECES.len())])
                .collect();
            let mut chunks = Vec::new();
            let mut rest = text.as_str();
            while !rest.is_empty() {
                let mut size = random_below(12).min(rest.len());
                while !rest.is_char_boundary(size) {
                    size += 1;
                }
                let (chunk, after) = rest.split_at(size);
                chunks.push(chunk);
                rest = after;
            }

            let mut buffer = LineBuffer::default();
            let lines = push_all(&mut buffer, chunks.iter().copied());
            assert_eq!(lines, whole_text_lines(&text), "chunks: {chunks:?}");
            let unfinished = text.rsplit('\n').next().unwrap_or_default();
            assert_eq!(buffer.push("\n"), [unfinished], "chunks: {chunks:?}");
        }
    }

    #[test]
    fn junk_is_counted_in_utf16_units() {
        assert_eq!(parse_line("a\u{1F600}"), Parsed::Junk { bytes: 3 });
    }
}
