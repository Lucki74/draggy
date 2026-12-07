//! Reads the parts of an Office package. A package is a zip file, so the zip crate does the container work.

use std::io::{Cursor, Read};

use zip::ZipArchive;
use zip::result::ZipError;

use crate::office_error::OfficeError;

/// An open package. A part that is not in the archive reads as None rather than as an error.
pub(crate) struct Package<'a> {
    archive: ZipArchive<Cursor<&'a [u8]>>,
    /// What the parts read so far inflated to, together.
    inflated: u64,
}

/// The most one part of a package may inflate to.
#[cfg(not(test))]
const MAX_PART_BYTES: u64 = 256 * 1024 * 1024;
/// Small under test, so the refusal can be shown with a part that is cheap to build.
#[cfg(test)]
const MAX_PART_BYTES: u64 = 1024 * 1024;

/// The most all the parts read from one package may inflate to, together.
#[cfg(not(test))]
const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;
#[cfg(test)]
const MAX_PACKAGE_BYTES: u64 = 4 * 1024 * 1024;

impl<'a> Package<'a> {
    pub(crate) fn open(bytes: &'a [u8]) -> Result<Self, OfficeError> {
        let archive = ZipArchive::new(Cursor::new(bytes)).map_err(|_| OfficeError::NotAPackage)?;
        Ok(Self {
            archive,
            inflated: 0,
        })
    }

    pub(crate) fn names(&self) -> Vec<String> {
        self.archive
            .file_names()
            .filter_map(|name| name.ok().map(|name| name.into_owned()))
            .collect()
    }

    /// The text of one part, with bytes that are not UTF-8 replaced, or None when the part is absent.
    pub(crate) fn text(&mut self, name: &str) -> Result<Option<String>, OfficeError> {
        let mut file = match self.archive.by_name(name) {
            Ok(file) => file,
            Err(ZipError::FileNotFound) => return Ok(None),
            Err(error) => return Err(OfficeError::Corrupt(error.to_string())),
        };
        // A few kilobytes of zip can inflate to gigabytes, so parts are read only up to sizes no real document has.
        let limit = MAX_PART_BYTES.min(MAX_PACKAGE_BYTES - self.inflated);
        let mut buffer = Vec::new();
        file.by_ref()
            .take(limit + 1)
            .read_to_end(&mut buffer)
            .map_err(|error| OfficeError::Corrupt(error.to_string()))?;
        if buffer.len() as u64 > limit {
            return Err(OfficeError::Corrupt(
                "a part of the package is too large".to_owned(),
            ));
        }
        self.inflated += buffer.len() as u64;
        Ok(Some(String::from_utf8_lossy(&buffer).into_owned()))
    }
}

/// The names of every entry in a package, directories included. Refuses bytes that are not a zip archive.
pub fn part_names(bytes: &[u8]) -> Result<Vec<String>, OfficeError> {
    Ok(Package::open(bytes)?.names())
}
