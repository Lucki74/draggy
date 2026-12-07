//! The Windows installer's Path step: `draggy-win.exe --cli-path add|remove <folder>` puts the folder holding
//! draggy.exe at the end of the user's Path, or takes it off. NSIS strings stop at 1024 characters, a Path does not.

use std::ffi::{OsStr, OsString};

/// The flag `nsis/hooks.nsi` passes. A test reads the hooks file to keep the two in step.
pub const FLAG: &str = "--cli-path";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Add,
    Remove,
}

/// The installer's request, when these are the arguments after the program name.
pub fn request(args: &[OsString]) -> Option<(Change, &OsStr)> {
    let [flag, change, dir] = args else {
        return None;
    };
    if flag != FLAG {
        return None;
    }
    let change = match change.to_str()? {
        "add" => Change::Add,
        "remove" => Change::Remove,
        _ => return None,
    };
    Some((change, dir.as_os_str()))
}

/// The new Path, or None when it stays as it is. Appended, so a draggy found earlier on the Path keeps winning.
pub fn changed(path: &str, change: Change, dir: &str) -> Option<String> {
    let present = path.split(';').any(|entry| same_dir(entry, dir));
    match change {
        Change::Add if present => None,
        Change::Add if path.is_empty() || path.ends_with(';') => Some(format!("{path}{dir}")),
        Change::Add => Some(format!("{path};{dir}")),
        Change::Remove if !present => None,
        // Only the matching entries go; every other character of the Path stays as it was.
        Change::Remove => Some(
            path.split(';')
                .filter(|entry| !same_dir(entry, dir))
                .collect::<Vec<_>>()
                .join(";"),
        ),
    }
}

/// Windows compares folders without case, and `C:\x\` names `C:\x`.
fn same_dir(entry: &str, dir: &str) -> bool {
    let plain = |text: &str| {
        text.trim()
            .trim_matches('"')
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
    };
    !plain(entry).is_empty() && plain(entry) == plain(dir)
}

/// Runs the installer's request and returns its exit code, or None when the arguments are not one.
#[cfg(windows)]
pub fn run(args: &[OsString]) -> Option<u8> {
    let (change, dir) = request(args)?;
    Some(match dir.to_str().map(|dir| user_path::edit(change, dir)) {
        Some(Ok(())) => 0,
        _ => 1,
    })
}

#[cfg(windows)]
mod user_path {
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, LPARAM, WPARAM};
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_EXPAND_SZ, REG_VALUE_TYPE, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ,
        RRF_RT_REG_SZ, RegGetValueW, RegSetKeyValueW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };
    use windows::core::w;

    use super::{Change, changed};

    /// Rewrites HKCU\Environment\Path in its own type, unexpanded, so `%VAR%` entries stay as the user wrote them.
    pub fn edit(change: Change, dir: &str) -> Result<(), String> {
        let (path, kind) = read()?;
        let Some(next) = changed(&path, change, dir) else {
            return Ok(());
        };
        let data: Vec<u16> = next.encode_utf16().chain([0]).collect();
        let bytes = u32::try_from(data.len() * 2).map_err(|_| "the Path is too long")?;
        // SAFETY: `data` is a live, nul-terminated UTF-16 buffer of `bytes` bytes.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                w!("Environment"),
                w!("Path"),
                kind.0,
                Some(data.as_ptr().cast()),
                bytes,
            )
        }
        .ok()
        .map_err(|error| error.to_string())?;
        // Explorer reads the new Path for programs it starts from now on; a hung window is skipped after 5 s.
        let topic = w!("Environment");
        // SAFETY: `topic` is a static nul-terminated string that outlives the call.
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(topic.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                5000,
                None,
            )
        };
        Ok(())
    }

    /// The Path and its type; a user without one gets REG_EXPAND_SZ, the type Windows gives it.
    fn read() -> Result<(String, REG_VALUE_TYPE), String> {
        let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
        let mut kind = REG_VALUE_TYPE::default();
        let mut size = 0u32;
        // SAFETY: a size query; every pointer is to a local.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Environment"),
                w!("Path"),
                flags,
                Some(&raw mut kind),
                None,
                Some(&raw mut size),
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok((String::new(), REG_EXPAND_SZ));
        }
        status.ok().map_err(|error| error.to_string())?;
        let mut data = vec![0u16; (size as usize).div_ceil(2)];
        // SAFETY: `data` holds `size` bytes, the size the query above returned.
        unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Environment"),
                w!("Path"),
                flags,
                Some(&raw mut kind),
                Some(data.as_mut_ptr().cast()),
                Some(&raw mut size),
            )
        }
        .ok()
        .map_err(|error| error.to_string())?;
        data.truncate(size as usize / 2);
        while data.last() == Some(&0) {
            data.pop();
        }
        // A Path that is not valid UTF-16 is left alone rather than written back changed.
        Ok((
            String::from_utf16(&data).map_err(|error| error.to_string())?,
            kind,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = r"C:\Users\Ann\AppData\Local\Draggy\bin";
    const HOOKS: &str = include_str!("../nsis/hooks.nsi");

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_the_installers_three_arguments_are_a_request() {
        let add = args(&[FLAG, "add", DIR]);
        assert_eq!(request(&add), Some((Change::Add, OsStr::new(DIR))));
        let remove = args(&[FLAG, "remove", DIR]);
        assert_eq!(request(&remove), Some((Change::Remove, OsStr::new(DIR))));
        for other in [
            &[][..],
            &[FLAG, "add"],
            &[FLAG, "drop", DIR],
            &["--cli", "add", DIR],
            &[FLAG, "add", DIR, "more"],
        ] {
            assert_eq!(request(&args(other)), None, "{other:?}");
        }
    }

    #[test]
    fn the_folder_goes_last_once_and_a_long_expandable_path_stays_whole() {
        let long = (0..80)
            .map(|n| format!(r"%USERPROFILE%\tools\seed-{n:02}"))
            .collect::<Vec<_>>()
            .join(";");
        assert!(long.len() > 2048);
        let added = changed(&long, Change::Add, DIR).expect("added");
        assert_eq!(added, format!("{long};{DIR}"));
        assert_eq!(changed(&added, Change::Add, DIR), None);
        assert_eq!(changed(&added, Change::Remove, DIR), Some(long));
    }

    #[test]
    fn an_entry_that_differs_in_case_quotes_or_a_trailing_slash_is_the_same_folder() {
        for written in [
            r"c:\users\ann\appdata\local\draggy\BIN",
            r"C:\Users\Ann\AppData\Local\Draggy\bin\",
            r"C:\Users\Ann\AppData\Local\Draggy\bin/",
            r#""C:\Users\Ann\AppData\Local\Draggy\bin""#,
            r" C:\Users\Ann\AppData\Local\Draggy\bin ",
        ] {
            let path = format!(r"C:\Windows;{written};D:\go\bin");
            assert_eq!(changed(&path, Change::Add, DIR), None, "{written}");
            assert_eq!(
                changed(&path, Change::Remove, DIR).as_deref(),
                Some(r"C:\Windows;D:\go\bin"),
                "{written}"
            );
        }
        let near = r"C:\Users\Ann\AppData\Local\Draggy\bin2";
        assert_eq!(changed(near, Change::Remove, DIR), None);
    }

    #[test]
    fn an_empty_path_or_a_trailing_semicolon_gets_no_empty_entry() {
        assert_eq!(changed("", Change::Add, DIR).as_deref(), Some(DIR));
        assert_eq!(
            changed(r"C:\a;", Change::Add, DIR),
            Some(format!(r"C:\a;{DIR}"))
        );
        assert_eq!(changed(DIR, Change::Remove, DIR).as_deref(), Some(""));
        assert_eq!(changed("", Change::Remove, DIR), None);
    }

    #[test]
    fn removing_keeps_every_other_entry_and_drops_each_copy() {
        let path = format!(r"C:\a;;{DIR};%LOCALAPPDATA%\x;{}", DIR.to_uppercase());
        assert_eq!(
            changed(&path, Change::Remove, DIR).as_deref(),
            Some(r"C:\a;;%LOCALAPPDATA%\x")
        );
    }

    /// The installer adds the folder when the command is chosen and removes it when it is not or on uninstall.
    #[test]
    fn the_installer_hooks_call_this_step() {
        let add = format!(r#"{FLAG} add "$INSTDIR\bin""#);
        let remove = format!(r#"{FLAG} remove "$INSTDIR\bin""#);
        let section = |name: &str| {
            let start = HOOKS.find(&format!("!macro {name}")).expect(name);
            let end = start + HOOKS[start..].find("!macroend").expect("macro end");
            &HOOKS[start..end]
        };
        let apply = section("DRAGGY_CLI_APPLY");
        assert!(apply.contains(&add) && apply.contains(&remove));
        assert!(apply.contains(r#"Delete "$INSTDIR\bin\draggy.exe""#));
        assert!(section("NSIS_HOOK_POSTINSTALL").contains("!insertmacro DRAGGY_CLI_APPLY"));
        let uninstall = section("NSIS_HOOK_PREUNINSTALL");
        assert!(uninstall.contains(&remove));
        assert!(uninstall.contains("taskkill /F /IM draggy.exe /T"));
        assert!(section("DRAGGY_CLI_CHOICE").contains(r#""/NOCLI""#));
    }
}
