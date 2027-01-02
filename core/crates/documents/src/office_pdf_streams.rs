//! Takes the filters off a PDF stream one at a time, so that what each of them gives is counted.
//! lopdf only counts what comes out in the end, which can be nothing at all.

use lopdf::{DecompressError, Dictionary, Error, Object, Stream};

/// What a stream costs at least. An empty one can be read many times over.
pub(crate) const STREAM_COST: usize = 256;
/// How many bytes may go through the filters for the cost of one that comes out. The steps of an ordinary stream stay
/// far below this, so it costs what it holds.
const WORK_PER_BYTE: usize = 4;
/// The most filters one stream may have. Files in use have one or two.
const MAX_FILTERS: usize = 8;

/// Why a stream could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotInflated {
    /// It or a step on the way to it is over the limit.
    TooLarge,
    Damaged,
}

/// What `stream` holds, and what reading it cost, which is more than `limit` when it is too large.
pub(crate) fn inflate(stream: &Stream, limit: usize) -> (Result<Vec<u8>, NotInflated>, usize) {
    let mut work = stream.content.len();
    let content = take_filters_off(stream, limit, &mut work);
    let size = match &content {
        Ok(content) => content.len(),
        Err(NotInflated::TooLarge) => limit.saturating_add(1),
        Err(NotInflated::Damaged) => 0,
    };
    let cost = size.max(work / WORK_PER_BYTE).max(STREAM_COST);
    (content, cost)
}

fn take_filters_off(
    stream: &Stream,
    limit: usize,
    work: &mut usize,
) -> Result<Vec<u8>, NotInflated> {
    let most_work = limit.saturating_mul(WORK_PER_BYTE);
    if *work > most_work {
        return Err(NotInflated::TooLarge);
    }
    let listed = stream.dict.get(b"Filter").and_then(Object::as_array);
    if listed.is_ok_and(|filters| filters.len() > MAX_FILTERS) {
        return Err(NotInflated::Damaged);
    }
    let filters = stream.filters().unwrap_or_default();
    if filters.is_empty() {
        return if stream.content.len() > limit {
            Err(NotInflated::TooLarge)
        } else {
            Ok(stream.content.clone())
        };
    }
    let settings = Settings::of(stream, limit)?;
    let mut content = stream.content.clone();
    for filter in filters {
        let predicted = settings.row > 0 && matches!(filter, b"FlateDecode" | b"LZWDecode");
        if predicted {
            // Rows that do not fit are thrown away, so what was inflated is measured without them first.
            *work += settings.row;
            let plain = settings.step(filter, content.clone(), false);
            *work += plain
                .decompressed_content_with_limit(limit)
                .map_or(limit, |plain| plain.len());
            if *work > most_work {
                return Err(NotInflated::TooLarge);
            }
        }
        let step = settings.step(filter, content, predicted);
        content = step
            .decompressed_content_with_limit(limit)
            .map_err(|error| match error {
                Error::Decompress(DecompressError::MemoryLimitExceeded { .. }) => {
                    NotInflated::TooLarge
                }
                _ => {
                    // How far Brotli came before the damage is not known.
                    if filter == b"BrotliDecode" {
                        *work += limit;
                    }
                    NotInflated::Damaged
                }
            })?;
        *work += content.len();
        if *work > most_work {
            return Err(NotInflated::TooLarge);
        }
    }
    Ok(content)
}

/// The settings of a stream's filters that lopdf reads.
struct Settings {
    numbers: Vec<(&'static str, i64)>,
    /// How many bytes one row of predicted data has, or 0 when nothing is predicted.
    row: usize,
}

impl Settings {
    fn of(stream: &Stream, limit: usize) -> Result<Self, NotInflated> {
        let params = stream.dict.get(b"DecodeParms");
        let params = params.and_then(Object::as_dict).ok();
        let number = |name: &str| params?.get(name.as_bytes()).ok()?.as_i64().ok();
        let names = [
            "Predictor",
            "Columns",
            "Colors",
            "BitsPerComponent",
            "EarlyChange",
        ];
        let numbers: Vec<_> = names
            .into_iter()
            .filter_map(|name| Some((name, number(name)?)))
            .collect();
        if !matches!(number("Predictor"), Some(2 | 10..=15)) {
            return Ok(Self { numbers, row: 0 });
        }
        // lopdf makes room for a whole row before it looks at the data.
        let size = |name, usual| usize::try_from(number(name).unwrap_or(usual).max(1)).ok();
        let row = size("Columns", 1)
            .zip(size("Colors", 1))
            .and_then(|(columns, colors)| columns.checked_mul(colors))
            .zip(size("BitsPerComponent", 8))
            .and_then(|(samples, bits)| samples.checked_mul(bits))
            .map(|bits| bits.div_ceil(8))
            .filter(|row| *row <= limit)
            .ok_or(NotInflated::Damaged)?;
        Ok(Self { numbers, row })
    }

    /// A stream that holds `content` under this one filter.
    fn step(&self, filter: &[u8], content: Vec<u8>, predicted: bool) -> Stream {
        let mut params = Dictionary::new();
        for (name, value) in &self.numbers {
            if predicted || *name != "Predictor" {
                params.set(*name, *value);
            }
        }
        let mut dict = Dictionary::new();
        dict.set("Filter", Object::Name(filter.to_vec()));
        dict.set("DecodeParms", params);
        Stream::new(dict, content)
    }
}
