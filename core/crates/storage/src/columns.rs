//! Columns of a row read as far as they can be. One damaged value must not hide everything beside it.

use rusqlite::Row;
use rusqlite::types::ValueRef;

/// A text column. A damaged byte becomes a replacement mark, and a value of another type is read as text.
pub(crate) fn text_in(row: &Row<'_>, at: usize) -> rusqlite::Result<Option<String>> {
    Ok(match row.get_ref(at)? {
        ValueRef::Null => None,
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
            Some(String::from_utf8_lossy(bytes).into_owned())
        }
        ValueRef::Integer(number) => Some(number.to_string()),
        ValueRef::Real(number) => Some(number.to_string()),
    })
}

/// A number column. A value that is none reads as 0.
pub(crate) fn number_in(row: &Row<'_>, at: usize) -> rusqlite::Result<f64> {
    Ok(match row.get_ref(at)? {
        ValueRef::Integer(number) => number as f64,
        ValueRef::Real(number) => number,
        _ => 0.0,
    })
}
