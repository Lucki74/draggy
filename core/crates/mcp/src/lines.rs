//! Splits what a server writes to stdout into JSON-RPC messages. Only the line framing lives here; reading the pipe is the caller's job.

use serde_json::Value;

use crate::js::{trim, utf16_len};

/// Holds back the tail of a chunk until the newline that completes it arrives.
#[derive(Debug, Default)]
pub struct LineBuffer {
    pending: String,
}

impl LineBuffer {
    /// The lines a chunk completes, without their newlines. A line split across chunks comes out whole, once.
    pub fn push(&mut self, chunk: &str) -> Vec<String> {
        // What is pending never holds a newline, so only the chunk is searched. Searching both on every chunk is quadratic for a long line.
        let Some((completing, tail)) = chunk.rsplit_once('\n') else {
            self.pending.push_str(chunk);
            return Vec::new();
        };

        let mut complete = std::mem::replace(&mut self.pending, tail.to_owned());
        complete.push_str(completing);
        complete.split('\n').map(str::to_owned).collect()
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
