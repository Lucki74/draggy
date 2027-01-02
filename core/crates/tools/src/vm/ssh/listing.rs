//! What the host's copy of the project holds: one record per entry from `find` and `stat`, in the forms GNU, BusyBox
//! and BSD know.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// A path relative to the project, `/` between parts, in the bytes the file system keeps, which may not be UTF-8.
pub(super) type Name = Vec<u8>;

/// Two writes closer together than this may leave the same change time: a kernel tick, and 10 ms on some file systems.
const FINE_TICK: i128 = 100_000_000;
/// The same where times are whole seconds, and on file systems that count in twos.
const COARSE_TICK: i128 = 3_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    File,
    Folder,
    /// A link, a pipe or a device. Never copied and never followed.
    Other,
}

/// An entry as the host's `stat` gives it. The change time also moves when a command puts the old time back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct There {
    pub(super) kind: Kind,
    pub(super) mode: u32,
    pub(super) len: u64,
    modified: i128,
    changed: i128,
}

#[derive(Debug, Default)]
pub(super) struct Listing {
    pub(super) entries: BTreeMap<Name, There>,
    /// Whether the folder is still the one this session made.
    pub(super) ours: bool,
    /// Whether `find` read every folder and `stat` every entry without an error.
    pub(super) whole: bool,
    /// The host's file system clock just before the listing.
    clock: i128,
}

impl Listing {
    pub(super) fn file(&self, name: &[u8]) -> Option<There> {
        self.entries
            .get(name)
            .copied()
            .filter(|there| there.kind == Kind::File)
    }

    /// Files whose names differ only in upper and lower case, each with another one of them.
    pub(super) fn twins(&self) -> BTreeMap<Name, Name> {
        let mut first: BTreeMap<String, &Name> = BTreeMap::new();
        let mut twins = BTreeMap::new();
        for (name, there) in &self.entries {
            if there.kind != Kind::File {
                continue;
            }
            let folded = String::from_utf8_lossy(name).to_lowercase();
            if let Some(other) = first.get(&folded) {
                twins.insert(name.clone(), (*other).clone());
                twins.insert((*other).clone(), name.clone());
            } else {
                first.insert(folded, name);
            }
        }
        twins
    }

    /// Whether `name` is a link there or lies behind one, so the listing cannot tell what became of it.
    pub(super) fn behind_link(&self, name: &[u8]) -> bool {
        let is_other = |name: &[u8]| {
            self.entries
                .get(name)
                .is_some_and(|there| there.kind == Kind::Other)
        };
        is_other(name) || folders_above(name).any(is_other)
    }

    /// Whether something else stands there where `name` should go as a `kind`, or in the path to it.
    pub(super) fn in_the_way(&self, name: &[u8], kind: Kind) -> bool {
        let other = |name: &[u8], kind| {
            self.entries
                .get(name)
                .is_some_and(|there| there.kind != kind)
        };
        other(name, kind) || folders_above(name).any(|folder| other(folder, Kind::Folder))
    }

    /// Whether times there are whole seconds.
    pub(super) fn coarse(&self) -> bool {
        self.clock % 1_000_000_000 == 0
    }

    /// Whether a later write could still leave `there` as it is, so the next listing alone would miss it.
    pub(super) fn too_fresh(&self, there: &There) -> bool {
        let tick = if self.coarse() {
            COARSE_TICK
        } else {
            FINE_TICK
        };
        there.changed + tick > self.clock
    }

    pub(super) fn folders(&self) -> BTreeSet<Name> {
        self.entries
            .iter()
            .filter(|(_, there)| there.kind == Kind::Folder)
            .map(|(name, _)| name.clone())
            .collect()
    }
}

/// The folders `name` lies in, the innermost first.
pub(super) fn folders_above(name: &[u8]) -> impl Iterator<Item = &[u8]> {
    (0..name.len())
        .rev()
        .filter(|&at| name[at] == b'/')
        .map(|at| &name[..at])
}

/// The script that lists `folder`. Each record starts with `//`, which no path from `find` holds, so a name with a
/// line break stays whole. The shell prints names beyond ASCII too, as some `stat` replace bytes that are not UTF-8.
/// BSD's `stat` ends a record with a line break only if the name has none at its end, so a dot goes between them.
/// `xargs` makes the groups, as a BusyBox `find` may drop one too large for the system and still report success.
pub(super) fn script(root: &str, folder: &str, mark: &str) -> String {
    format!(
        "cd '{root}/{folder}' 2>/dev/null || {{ echo //lost; exit 0; }}\n\
         [ -f '{mark}' ] || echo //lost\n\
         touch '../{folder}.clock'\n\
         if stat -c %n . >/dev/null 2>&1; then set -- -c '//x%f %s %.9Y %.9Z %n'\n\
         else set -- -f '//o%p %z %Fm %Fc %N.'; fi\n\
         stat \"$@\" '../{folder}.clock'\n\
         exec 3>&1\n\
         ended=$({{ {{ find . -path ./.git -prune -o -print0; echo $? >&4; }} | xargs -0 /bin/sh -c '\n\
         how=$1 format=$2; shift 2\n\
         LC_ALL=C\n\
         case \"$*\" in *[!\\ -~]*) printf \"//n%s\\n\" \"$@\";; esac\n\
         exec stat \"$how\" \"$format\" \"$@\"' sh \"$@\" >&3; echo $? >&4; }} 4>&1)\n\
         echo //end $ended\n"
    )
}

/// Reads what `script` printed. None when it is cut short or the host lacks one of the tools.
pub(super) fn parse(output: &[u8], mark: &str) -> Option<Listing> {
    let mut listing = Listing {
        ours: true,
        ..Listing::default()
    };
    let (mut clock, mut ended) = (None, false);
    let mut names = VecDeque::new();
    for record in records(output) {
        if record == b"lost\n" {
            listing.ours = false;
        } else if let Some(status) = record.strip_prefix(b"end ") {
            // What a shell answers for a program it cannot find.
            ended = !status.windows(3).any(|code| code == b"127");
            listing.whole = status == b"0 0\n";
        } else if let Some(name) = record.strip_prefix(b"n") {
            names.push_back(name.strip_suffix(b"\n")?);
        } else {
            let (told, there) = entry(record)?;
            // In the same order, less those `stat` could not read.
            let name = std::iter::from_fn(|| names.pop_front())
                .find(|name| *name == told || String::from_utf8_lossy(name).as_bytes() == told)
                .unwrap_or(told);
            match name.strip_prefix(b"./") {
                Some(name) if name.rsplit(|&byte| byte == b'/').next() != Some(mark.as_bytes()) => {
                    listing.entries.insert(name.to_vec(), there);
                }
                None if name.ends_with(b".clock") => clock = Some(there.changed),
                _ => {}
            }
        }
    }
    if !listing.ours && !ended {
        return Some(listing);
    }
    listing.clock = clock?;
    ended.then_some(listing)
}

fn records(output: &[u8]) -> Vec<&[u8]> {
    let mut starts: Vec<usize> = Vec::new();
    let mut at = 0;
    while at + 1 < output.len() {
        if &output[at..at + 2] == b"//" {
            starts.push(at);
            at += 2;
        } else {
            at += 1;
        }
    }
    let ends = starts.iter().skip(1).copied().chain([output.len()]);
    starts
        .iter()
        .zip(ends)
        .map(|(&start, end)| &output[start + 2..end])
        .collect()
}

/// `x81a4 7 1782276380.468670100 1782276380.468670100 ./name` and a line break.
fn entry(record: &[u8]) -> Option<(&[u8], There)> {
    let mut parts = record.splitn(5, |&byte| byte == b' ');
    let mut text = || std::str::from_utf8(parts.next()?).ok();
    let mode = text()?;
    let (mode, end) = match mode.split_at_checked(1)? {
        ("x", digits) => (u32::from_str_radix(digits, 16).ok()?, &b"\n"[..]),
        ("o", digits) => (u32::from_str_radix(digits, 8).ok()?, &b".\n"[..]),
        _ => return None,
    };
    let len = text()?.parse().ok()?;
    let (modified, changed) = (nanoseconds(text()?)?, nanoseconds(text()?)?);
    let name = parts.next()?.strip_suffix(end)?;
    let kind = match mode & 0o170_000 {
        0o100_000 => Kind::File,
        0o040_000 => Kind::Folder,
        _ => Kind::Other,
    };
    Some((
        name,
        There {
            kind,
            mode: mode & 0o777,
            len,
            modified,
            changed,
        },
    ))
}

/// `1782276380.468670100`, or whole seconds, as nanoseconds. A time before 1970 only has to stay the same number.
fn nanoseconds(text: &str) -> Option<i128> {
    let (seconds, fraction) = text.split_once('.').unwrap_or((text, "0"));
    let fraction: String = fraction
        .chars()
        .chain("000000000".chars())
        .take(9)
        .collect();
    Some(seconds.parse::<i128>().ok()? * 1_000_000_000 + fraction.parse::<i128>().ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARK: &str = ".draggy-sandbox-1";

    #[test]
    fn each_dialect_reads_the_same_and_a_name_may_break_the_line() {
        let gnu = b"//x81a4 0 9.000000007 9.000000007 ../k-1.clock\n//x41ed 4096 5.5 5.5 .\n//x81ed 7 5.500000000 6.25 ./a\nb\n\n//x81a4 0 1 1 ./.draggy-sandbox-1\n//end 0 0\n";
        let bsd = b"//o100644 0 9.000000007 9.000000007 ../k-1.clock.\n//o40755 64 5.500000000 5.500000000 ..\n//n./a\nb\n\n//o100755 7 5.500000000 6.250000000 ./a\nb\n.\n//end 0 0\n";
        for output in [&gnu[..], &bsd[..]] {
            let listing = parse(output, MARK).expect("reads");
            assert!(listing.ours && listing.whole && !listing.coarse());
            let there = listing.file(b"a\nb\n").expect("file");
            assert_eq!((there.mode, there.len), (0o755, 7));
            assert_eq!(there.changed, 6_250_000_000);
            assert_eq!(listing.entries.len(), 1, "the mark is not the project's");
        }
    }

    #[test]
    fn names_keep_the_bytes_that_stat_replaces() {
        let output = b"//x81a4 0 9 9 ../k.clock\n//n./gone\n//n./caf\xe9\n//n./b\n//x81a4 7 5 5 ./caf\xef\xbf\xbd\n//x81a4 7 5 5 ./b\n//end 0 123\n";
        let listing = parse(output, MARK).expect("reads");
        let names: Vec<&[u8]> = listing.entries.keys().map(Vec::as_slice).collect();
        assert_eq!(names, [&b"b"[..], b"caf\xe9"]);
    }

    #[test]
    fn a_listing_cut_short_is_no_listing() {
        let whole =
            b"//x81a4 0 9 9 ../k-1.clock\n//x81a4 7 5 5 ./a\n//x81a4 7 5 5 ./b\n//end 0 0\n";
        for length in 0..whole.len() - 1 {
            let cut = parse(&whole[..length], MARK);
            assert!(cut.is_none_or(|listing| !listing.whole), "{length}");
        }
        assert!(parse(b"sh: stat: not found\n//end 0 127\n", MARK).is_none());
        let errors = b"//x81a4 0 9 9 ../k-1.clock\n//x81a4 7 5 5 ./a\n//end 0 123\n";
        assert!(!parse(errors, MARK).expect("reads").whole);
    }

    #[test]
    fn a_folder_without_our_mark_is_not_ours() {
        assert!(!parse(b"//lost\n", MARK).expect("reads").ours);
        let emptied = b"//lost\n//x81a4 0 9 9 ../k-1.clock\n//end 0 0\n";
        assert!(!parse(emptied, MARK).expect("reads").ours);
    }

    #[test]
    fn a_file_changed_just_before_the_listing_is_too_fresh() {
        let fresh = |changed: &str, clock: &str| {
            let output = format!(
                "//x81a4 0 {clock} {clock} ../k.clock\n//x81a4 1 1 {changed} ./a\n//end 0 0\n"
            );
            let listing = parse(output.as_bytes(), MARK).expect("reads");
            listing.too_fresh(&listing.file(b"a").expect("file"))
        };
        assert!(fresh("20.95", "21.000000001"));
        assert!(!fresh("20.5", "21.000000001"));
        assert!(fresh("19", "21"), "whole seconds say less");
        assert!(!fresh("18", "21"));
        assert!(fresh("90", "21"), "a clock set back");
    }

    #[test]
    fn names_that_differ_only_in_case_are_found() {
        let output = b"//x81a4 0 9 9 ../k.clock\n//x81a4 1 1 1 ./Src/a\n//x81a4 1 1 1 ./src/A\n//x81a4 1 1 1 ./b\n//end 0 0\n";
        let twins = parse(output, MARK).expect("reads").twins();
        assert_eq!(twins.len(), 2);
        assert_eq!(twins[&b"Src/a"[..]], b"src/A");
        assert_eq!(twins[&b"src/A"[..]], b"Src/a");
    }

    #[test]
    fn a_name_behind_a_link_is_known_as_such() {
        let output = b"//xa1ff 3 1 1 ./data\n//x81a4 0 9 9 ../k.clock\n//end 0 0\n";
        let listing = parse(output, MARK).expect("reads");
        assert!(listing.behind_link(b"data/deep/a"));
        assert!(listing.behind_link(b"data"));
        assert!(!listing.behind_link(b"database/a"));
        assert!(listing.in_the_way(b"data", Kind::Folder));
        assert!(listing.in_the_way(b"data/a", Kind::File));
        assert!(!listing.in_the_way(b"database/a", Kind::File));
    }
}
