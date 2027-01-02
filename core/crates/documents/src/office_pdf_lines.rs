//! Joins the pieces of text drawn on a PDF page into lines. A gap between two pieces becomes a space, a wide one a tab.

/// The longest a gap may be and still belong to one word, in ems.
const WORD_GAP: f32 = 0.15;
/// A gap wider than this, in ems, keeps two table cells apart.
const CELL_GAP: f32 = 1.0;
/// How far a piece may leave the line, or run into the piece before it, in ems.
const OFF_LINE: f32 = 0.15;
const OVERLAP: f32 = 0.3;
/// Letters spaced further apart than this are single letters, not a word in wide spacing.
const LETTER_SPACING: f32 = 0.75;
/// The fewest letters in a row whose spacing tells how wide a word is set.
const SPACED_LETTERS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Point {
    pub(crate) x: f32,
    pub(crate) y: f32,
}

impl Point {
    fn minus(self, other: Self) -> Self {
        Self {
            x: self.x - other.x,
            y: self.y - other.y,
        }
    }

    fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y
    }

    fn length(self) -> f32 {
        self.x.hypot(self.y)
    }
}

/// Where a piece of text stands on the page. `em` is one em along the direction of writing.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Place {
    pub(crate) start: Point,
    pub(crate) end: Point,
    pub(crate) em: Point,
}

/// How a piece follows the one before it.
enum Step {
    NewLine,
    /// On the same line, this many ems away.
    Right(f32),
    /// On the same line, before everything on it.
    Left(f32),
}

/// The text of a page, line by line.
#[derive(Default)]
pub(crate) struct Lines {
    done: String,
    line: String,
    /// Where the pieces of the line begin, except the first, and the gap in front of each.
    gaps: Vec<(usize, f32)>,
    last: Option<Place>,
    /// The start of the piece furthest back on the line.
    first: Option<Point>,
    right_to_left: bool,
    new_object: bool,
    ended: bool,
    written: usize,
}

impl Lines {
    /// How many bytes of text were added so far.
    pub(crate) fn written(&self) -> usize {
        self.written
    }

    /// The next piece starts a new line, wherever it stands.
    pub(crate) fn end_line(&mut self) {
        self.ended = true;
    }

    /// A text object ended. What follows is on the same line only when it goes on beside it.
    pub(crate) fn end_object(&mut self) {
        self.new_object = true;
    }

    pub(crate) fn add(&mut self, piece: &str, place: Place) {
        if piece.is_empty() {
            return;
        }
        self.written += piece.len();
        let right_to_left = self.right_to_left || piece.chars().any(is_right_to_left);
        let step = match self.last {
            Some(last) if !self.ended => self.step(last, place, right_to_left),
            _ => Step::NewLine,
        };
        match step {
            Step::NewLine => {
                self.finish_line();
                self.right_to_left = piece.chars().any(is_right_to_left);
                self.first = Some(place.start);
            }
            Step::Right(gap) => self.gaps.push((self.line.len(), gap)),
            Step::Left(gap) => {
                self.gaps.push((self.line.len(), gap));
                self.first = Some(place.start);
            }
        }
        self.right_to_left |= right_to_left;
        self.line.push_str(piece);
        self.last = Some(place);
        self.new_object = false;
        self.ended = false;
    }

    fn step(&self, last: Place, place: Place, right_to_left: bool) -> Step {
        let em = if last.em.length() > place.em.length() {
            last.em
        } else {
            place.em
        };
        let square = em.dot(em);
        if !(square.is_normal() && square.is_finite()) {
            // Text without a size has only its height to go by.
            return if last.start.y == place.start.y {
                Step::Right(0.0)
            } else {
                Step::NewLine
            };
        }
        let same_way = last.em.dot(place.em) / (last.em.length() * place.em.length()) > 0.98;
        let move_to = place.start.minus(last.end);
        let across = (move_to.x * em.y - move_to.y * em.x) / square;
        if !same_way || across.is_nan() || across.abs() > OFF_LINE {
            return Step::NewLine;
        }
        let right = move_to.dot(em) / square;
        if right >= -OVERLAP {
            return Step::Right(right);
        }
        let first = self.first.unwrap_or(last.start);
        let left = first.minus(place.end).dot(em) / square;
        if left >= -OVERLAP {
            // Hebrew and Arabic go on to the left. Other text there is a cell or a column of its own.
            return if right_to_left {
                Step::Left(left)
            } else {
                Step::NewLine
            };
        }
        if self.new_object {
            Step::NewLine
        } else {
            Step::Right(0.0)
        }
    }

    /// Writes the line out, with one space or tab for each stretch of blanks.
    fn finish_line(&mut self) {
        if self.line.is_empty() {
            return;
        }
        let spacing = letter_spacing(&self.line, &self.gaps);
        let mut gaps = self.gaps.iter().zip(spacing).peekable();
        let start = self.done.len();
        let mut blank = None;
        for (index, letter) in self.line.char_indices() {
            while let Some(((_, gap), spacing)) = gaps.next_if(|((at, _), _)| *at <= index) {
                if *gap > spacing + CELL_GAP {
                    blank = Some('\t');
                } else if *gap > spacing + WORD_GAP {
                    blank = blank.or(Some(' '));
                }
            }
            if matches!(letter, ' ' | '\t') {
                blank = blank.or(Some(' '));
                continue;
            }
            if let Some(blank) = blank.take()
                && self.done.len() > start
            {
                self.done.push(blank);
            }
            self.done.push(letter);
        }
        self.done.push('\n');
        self.line.clear();
        self.gaps.clear();
    }

    pub(crate) fn into_text(mut self) -> String {
        self.finish_line();
        self.done
    }
}

/// For each gap, how far apart the letters around it are set. That is 0, except in words drawn letter by letter with
/// wide spacing.
fn letter_spacing(line: &str, gaps: &[(usize, f32)]) -> Vec<f32> {
    let mut spacing = vec![0.0; gaps.len()];
    let starts = std::iter::once(0).chain(gaps.iter().map(|(at, _)| *at));
    let ends = gaps.iter().map(|(at, _)| *at).chain([line.len()]);
    let mut run = 0;
    let mut letters = 0;
    let mut spaces = 0;
    for (piece, (start, end)) in starts.zip(ends).enumerate() {
        let mut drawn = line[start..end].chars();
        let single = match (drawn.next(), drawn.next()) {
            (Some(letter), None) => Some(letter),
            _ => None,
        };
        if let Some(letter) = single {
            run += 1;
            spaces += usize::from(letter.is_whitespace());
            letters += usize::from(letter.is_alphabetic());
        }
        if single.is_none() || piece == gaps.len() {
            let after = if single.is_none() { piece } else { piece + 1 };
            // Digits in a row may be the cells of a table, so letters must be the larger part.
            if letters >= SPACED_LETTERS && letters * 2 >= run - spaces {
                let inside = after - run..after - 1;
                let mut widths: Vec<f32> = gaps[inside.clone()].iter().map(|gap| gap.1).collect();
                widths.sort_by(f32::total_cmp);
                let middle = widths[(widths.len() - 1) / 2];
                if middle > WORD_GAP && middle <= LETTER_SPACING {
                    spacing[inside].fill(middle);
                }
            }
            run = 0;
            letters = 0;
            spaces = 0;
        }
    }
    spacing
}

fn is_right_to_left(letter: char) -> bool {
    matches!(letter, '\u{590}'..='\u{8FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}')
}
