//! Shows the numbers of a worksheet that stand for dates and times.

/// The seconds of one day.
const DAY: i64 = 86_400;
/// The days between the two dates a workbook may count from, 1899-12-30 and 1904-01-01.
const DAYS_TO_1904: f64 = 1462.0;
/// The serial numbers of the years 0 and 10000. What lies outside is not a date.
const DATES: std::ops::Range<f64> = -693_958.0..2_958_466.0;

/// What a number format shows. Times go down to the minute or the second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NumberFormat {
    Number,
    Date,
    Time {
        seconds: bool,
    },
    DateTime {
        seconds: bool,
    },
    /// A length of time, whose hours go on past 24.
    Elapsed {
        seconds: bool,
    },
}

impl NumberFormat {
    /// The formats a file names only by number.
    pub(crate) fn built_in(id: u64) -> Self {
        match id {
            18 | 20 => Self::Time { seconds: false },
            19 | 21 | 45 | 47 => Self::Time { seconds: true },
            22 => Self::DateTime { seconds: false },
            46 => Self::Elapsed { seconds: true },
            // Used by the Chinese, Japanese and Korean versions. Some show a date in one and a time in another.
            32 | 33 => Self::Time { seconds: id == 33 },
            34 | 35 | 55 | 56 => Self::DateTime { seconds: false },
            14..=17 | 27..=31 | 36 | 50..=54 | 57 | 58 => Self::Date,
            _ => Self::Number,
        }
    }

    /// Reads a format code like `dd.mm.yyyy h:mm`. Only its first part counts, which is for positive numbers.
    pub(crate) fn from_code(code: &str) -> Self {
        let Some((units, elapsed)) = units(code) else {
            return Self::Number;
        };
        let mut date = false;
        let mut time = false;
        for (index, unit) in units.iter().enumerate() {
            match unit {
                'h' | 's' => time = true,
                // An m stands for minutes after the hours or before the seconds, and for the month elsewhere.
                'm' => {
                    let after_hours = index > 0 && units[index - 1] == 'h';
                    if after_hours || units.get(index + 1) == Some(&'s') {
                        time = true;
                    } else {
                        date = true;
                    }
                }
                _ => date = true,
            }
        }
        let seconds = units.contains(&'s');
        match (elapsed, date, time) {
            (true, ..) => Self::Elapsed { seconds },
            (_, true, true) => Self::DateTime { seconds },
            (_, true, false) => Self::Date,
            (_, false, true) => Self::Time { seconds },
            (_, false, false) => Self::Number,
        }
    }

    /// The date or time `serial` stands for. None for a plain number and for one that is no date.
    pub(crate) fn show(self, serial: f64, from_1904: bool) -> Option<String> {
        // Whole seconds, as a time like 17:30 is kept as 0.729166666.
        let total = (serial * DAY as f64).round() as i64;
        let date = || {
            let serial = if from_1904 {
                serial + DAYS_TO_1904
            } else {
                serial
            };
            if !DATES.contains(&serial) {
                return None;
            }
            let total = (serial * DAY as f64).round() as i64;
            let (year, month, day) = civil_from_days(total.div_euclid(DAY) - 25_569);
            Some(format!("{year:04}-{month:02}-{day:02}"))
        };
        match self {
            Self::Number => None,
            Self::Date => date(),
            Self::DateTime { seconds } => Some(format!(
                "{} {}",
                date()?,
                clock(total.rem_euclid(DAY), seconds)
            )),
            Self::Time { seconds } if serial >= 0.0 => Some(clock(total.rem_euclid(DAY), seconds)),
            Self::Time { .. } => None,
            Self::Elapsed { seconds } if DATES.contains(&serial) => {
                let sign = if total < 0 { "-" } else { "" };
                Some(format!("{sign}{}", clock(total.abs(), seconds)))
            }
            Self::Elapsed { .. } => None,
        }
    }
}

/// The date and time letters of the first part of a format code, one for each run of them, and whether one of them
/// counts on, like `[h]`. None when there are none.
fn units(code: &str) -> Option<(Vec<char>, bool)> {
    let mut units: Vec<char> = Vec::new();
    let mut elapsed = false;
    let mut last = ' ';
    let code = code.to_lowercase().replace("am/pm", "").replace("a/p", "");
    let mut rest = code.chars();
    while let Some(letter) = rest.next() {
        match letter {
            ';' => break,
            '"' => drop(rest.by_ref().find(|ch| *ch == '"')),
            // The next character is shown as it is, or only its width is left free.
            '\\' | '_' | '*' => drop(rest.next()),
            '[' => {
                let inside: String = rest.by_ref().take_while(|ch| *ch != ']').collect();
                let unit = inside.chars().next().unwrap_or(' ');
                if matches!(unit, 'h' | 'm' | 's') && inside.chars().all(|ch| ch == unit) {
                    elapsed = true;
                    units.push(unit);
                }
            }
            'y' | 'm' | 'd' | 'h' | 's' if letter != last => units.push(letter),
            // Years of the Buddhist calendar.
            'b' if last == 'b' => units.push('y'),
            _ => {}
        }
        last = letter;
    }
    (!units.is_empty()).then_some((units, elapsed))
}

fn clock(total: i64, seconds: bool) -> String {
    let (hours, minutes) = (total / 3600, total / 60 % 60);
    if seconds {
        format!("{hours:02}:{minutes:02}:{:02}", total % 60)
    } else {
        format!("{hours:02}:{minutes:02}")
    }
}

/// A date that is kept as text, like `2026-01-15T09:00:00Z`, written like the other dates.
pub(crate) fn date_time_text(raw: &str) -> String {
    let text = raw.trim().trim_end_matches('Z');
    let Some((date, time)) = text.split_once('T') else {
        return text.to_owned();
    };
    let time = time.split('.').next().unwrap_or(time);
    if date.is_empty() || matches!(time, "00:00:00" | "00:00" | "") {
        return format!("{date}{}", if date.is_empty() { time } else { "" });
    }
    format!("{date} {time}")
}

/// The civil date of a count of days since 1970-01-01, proleptic Gregorian.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month as u32, day as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(code: &str, serial: f64) -> Option<String> {
        NumberFormat::from_code(code).show(serial, false)
    }

    #[test]
    fn a_format_code_says_what_is_shown() {
        for (code, expected) in [
            ("dd/mm/yyyy", "2024-03-15"),
            ("[$-409]d-mmm;@", "2024-03-15"),
            ("DD.MM.YYYY HH:MM", "2024-03-15 13:30"),
            ("m/d/yy h:mm:ss AM/PM", "2024-03-15 13:30:00"),
            ("h:mm", "13:30"),
            ("hh\\:mm\\:ss", "13:30:00"),
            ("mm:ss.0", "13:30:00"),
            ("[$-F400]h:mm:ss\\ AM/PM", "13:30:00"),
            ("[Red]yyyy\"-\"mm", "2024-03-15"),
        ] {
            assert_eq!(shown(code, 45366.5625).as_deref(), Some(expected), "{code}");
        }
        for code in [
            "General",
            "0.00",
            "\"days\"0",
            "0\\d",
            "#,##0_d",
            "0 \"bps\"",
            "[Red]0",
            "0.00E+00",
            "@",
            "0;yyyy",
        ] {
            assert_eq!(shown(code, 45366.5625), None, "{code}");
        }
    }

    #[test]
    fn hours_that_add_up_go_past_a_day() {
        assert_eq!(shown("[h]:mm", 1.6041666).as_deref(), Some("38:30"));
        assert_eq!(shown("[hh]:mm:ss", 0.375).as_deref(), Some("09:00:00"));
        assert_eq!(shown("[mm]:ss", 0.0625).as_deref(), Some("01:30:00"));
        assert_eq!(shown("[h]:mm", -0.0625).as_deref(), Some("-01:30"));
        assert_eq!(shown("h:mm", 1.0625).as_deref(), Some("01:30"));
    }

    #[test]
    fn a_time_just_short_of_the_minute_is_that_minute() {
        assert_eq!(shown("h:mm", 0.72916666).as_deref(), Some("17:30"));
        assert_eq!(
            shown("yyyy-mm-dd hh:mm", 45365.999999999).as_deref(),
            Some("2024-03-15 00:00")
        );
        assert_eq!(shown("h:mm", 0.9999999999).as_deref(), Some("00:00"));
    }

    #[test]
    fn days_count_from_1899_or_1904() {
        let date = |serial, from_1904| NumberFormat::Date.show(serial, from_1904);
        assert_eq!(date(46037.0, false).as_deref(), Some("2026-01-15"));
        assert_eq!(date(44575.0, true).as_deref(), Some("2026-01-15"));
        assert_eq!(date(0.0, true).as_deref(), Some("1904-01-01"));
        assert_eq!(date(61.0, false).as_deref(), Some("1900-03-01"));
        assert_eq!(date(2_958_465.0, false).as_deref(), Some("9999-12-31"));
        for outside in [2_958_466.0, -1e9, 1e300, f64::MAX] {
            assert_eq!(date(outside, false), None);
            assert_eq!(
                NumberFormat::Elapsed { seconds: true }.show(outside, false),
                None
            );
        }
    }

    #[test]
    fn dates_kept_as_text_look_like_the_others() {
        assert_eq!(date_time_text("2026-01-15T00:00:00Z"), "2026-01-15");
        assert_eq!(
            date_time_text("2026-01-15T09:30:00.000"),
            "2026-01-15 09:30:00"
        );
        assert_eq!(date_time_text("2026-01-15"), "2026-01-15");
    }
}
