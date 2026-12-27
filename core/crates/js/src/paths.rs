//! What a path names by its text alone, for the crates that decide before the disk is asked.

/// Names Windows looks through in front of a device's own.
const WRAPPERS: [&str; 6] = [
    "globalroot",
    "global",
    "global??",
    "??",
    "device",
    "dosdevices",
];

/// The share or the device a path names, as "host/share" in small letters, whichever way its separators lean. None for
/// a path on a drive of this computer, also in a long form such as `\\?\C:\`.
pub fn elsewhere(path: &str) -> Option<String> {
    let text = path.replace('\\', "/").to_lowercase();
    let device = ["//?/", "//./", "/??/"]
        .iter()
        .find_map(|start| text.strip_prefix(start));
    let rest = match device {
        Some(rest) => rest,
        None => text.strip_prefix("//")?,
    };
    let mut names = rest
        .split('/')
        .filter(|name| !name.is_empty() && *name != ".")
        .peekable();
    if device.is_some() {
        while names.next_if(|name| WRAPPERS.contains(name)).is_some() {}
        // Where a ".." leads depends on who reads the path, so one with it is on no drive.
        let folded = !rest.split('/').any(|name| name == "..");
        if names.next_if(|name| folded && is_drive(name)).is_some() {
            return None;
        }
        names.next_if_eq(&"unc");
    }
    Some(names.take(2).collect::<Vec<_>>().join("/"))
}

/// Whether a device is a drive of this computer: its letter, its volume or its partition.
fn is_drive(name: &str) -> bool {
    let partition = name.strip_prefix("harddiskvolume");
    matches!(name.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic())
        || (name.starts_with("volume{") && name.ends_with('}'))
        || partition.is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_or_a_device_is_known_by_its_text() {
        for (path, name) in [
            (r"\\Host\Share\a.png", "host/share"),
            ("//host/share/a.png", "host/share"),
            (r"\/host\share", "host/share"),
            (r"\\?\UNC\host\share\a.png", "host/share"),
            (r"\??\UNC\host\share", "host/share"),
            (r"\\host", "host"),
            (r"\\", ""),
            (r"\\.\pipe\name", "pipe/name"),
            (r"\\?\GLOBALROOT\Device\Mup\host\share", "mup/host"),
            (r"\\.\C:\..\UNC\host\share", "c:/.."),
            (r"\\?\C:notes", "c:notes"),
        ] {
            assert_eq!(elsewhere(path).as_deref(), Some(name), "{path}");
        }
    }

    #[test]
    fn a_path_on_a_drive_is_not_elsewhere_however_it_is_written() {
        for path in [
            r"C:\project\a.png",
            r"\\?\C:\project\a.png",
            r"\\.\c:\project\a.png",
            r"\\?\Volume{0a1b-2c3d}\project\a.png",
            r"\\?\GLOBALROOT\Device\HarddiskVolume3\project\a.png",
            r"\\.\GLOBALROOT\??\C:\project",
            r"src\\a.png",
            "src//a.png",
            "/home/me/a.png",
            r"\project\a.png",
        ] {
            assert_eq!(elsewhere(path), None, "{path}");
        }
    }
}
