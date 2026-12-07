//! Puts the `bin` folder holding the `draggy` command-line program on the user's PATH. The Windows installer runs
//! `draggy-win.exe --add-cli-to-path` after copying files and `--remove-cli-from-path` before deleting them.

/// `path` with `dir` added at the end, or None when it is already there. Always adding `;dir` lets
/// [`without_dir`] give back exactly the old value, a trailing `;` included.
pub fn with_dir(path: &str, dir: &str) -> Option<String> {
    if path.split(';').any(|entry| same_dir(entry, dir)) {
        return None;
    }
    Some(if path.is_empty() {
        dir.to_owned()
    } else {
        format!("{path};{dir}")
    })
}

/// `path` without `dir`, or None when it is not there. The other entries stay as they were.
pub fn without_dir(path: &str, dir: &str) -> Option<String> {
    let entries: Vec<&str> = path.split(';').collect();
    let kept: Vec<&str> = entries
        .iter()
        .copied()
        .filter(|entry| !same_dir(entry, dir))
        .collect();
    (kept.len() != entries.len()).then(|| kept.join(";"))
}

/// Windows compares folder names without case, and a trailing backslash names the same folder.
fn same_dir(entry: &str, dir: &str) -> bool {
    entry.trim_end_matches('\\').to_lowercase() == dir.trim_end_matches('\\').to_lowercase()
}

/// `dir` when it can be one PATH entry. A `;` in a folder name would split it into entries that name nothing.
#[cfg(any(windows, test))]
fn one_entry(dir: &str) -> Result<&str, String> {
    if dir.contains(';') {
        return Err("The install folder's name has a semicolon.".into());
    }
    Ok(dir)
}

/// The installer's add flag. `hooks.nsi` passes it, and the hooks.nsi test reads it from here.
pub const ADD: &str = "--add-cli-to-path";
/// The installer's remove flag. See [`ADD`].
pub const REMOVE: &str = "--remove-cli-from-path";

/// The installer's step, run instead of the app, or None to start the app.
#[cfg(windows)]
pub fn from_args() -> Option<std::process::ExitCode> {
    let add = match std::env::args_os().nth(1)?.to_str()? {
        s if s == ADD => true,
        s if s == REMOVE => false,
        _ => return None,
    };
    let result = std::env::current_exe()
        .map_err(|error| error.to_string())
        .and_then(|exe| {
            let dir = exe.with_file_name("bin");
            let dir = dir
                .to_str()
                .ok_or("The install folder's name is not valid Unicode.")?;
            let dir = one_entry(dir)?;
            registry::edit("Environment", "Path", dir, add)
        });
    Some(match result {
        Ok(changed) => {
            if changed {
                registry::announce();
            }
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            println!("PATH was not changed: {error}");
            std::process::ExitCode::FAILURE
        }
    })
}

#[cfg(windows)]
pub mod registry {
    use windows::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, LPARAM, WIN32_ERROR, WPARAM,
    };
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ, REG_SZ,
        REG_VALUE_TYPE, RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
        RegSetValueExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };
    use windows::core::{HSTRING, w};

    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: the handle came from RegOpenKeyExW and is closed once.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }

    fn check(code: WIN32_ERROR, what: &str) -> Result<(), String> {
        if code == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("{what} failed: {}", code.to_hresult().message()))
        }
    }

    /// Adds or removes `dir` in the value `name` of HKCU\`subkey`, whole at any length, keeping its type so
    /// `%VAR%` entries still expand. Returns whether it changed anything.
    pub fn edit(subkey: &str, name: &str, dir: &str, add: bool) -> Result<bool, String> {
        let mut key = HKEY::default();
        // SAFETY: the out pointer is valid for the call; the handle is closed by Key's Drop.
        check(
            unsafe {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    &HSTRING::from(subkey),
                    None,
                    KEY_QUERY_VALUE | KEY_SET_VALUE,
                    &mut key,
                )
            },
            "Opening the environment key",
        )?;
        let key = Key(key);
        let name = HSTRING::from(name);
        let (old, kind) = read(&key, &name)?;
        let new = if add {
            super::with_dir(&old, dir)
        } else {
            super::without_dir(&old, dir)
        };
        let Some(new) = new else { return Ok(false) };
        if new.is_empty() {
            // SAFETY: key is open with KEY_SET_VALUE.
            check(unsafe { RegDeleteValueW(key.0, &name) }, "Removing PATH")?;
        } else {
            let mut wide: Vec<u16> = new.encode_utf16().collect();
            wide.push(0);
            let bytes: Vec<u8> = wide.iter().flat_map(|unit| unit.to_le_bytes()).collect();
            // SAFETY: key is open with KEY_SET_VALUE; bytes is a NUL-terminated UTF-16 string.
            check(
                unsafe { RegSetValueExW(key.0, &name, None, kind, Some(&bytes)) },
                "Writing PATH",
            )?;
        }
        Ok(true)
    }

    /// The value and its type, or an empty REG_EXPAND_SZ when there is none, as Windows creates one.
    fn read(key: &Key, name: &HSTRING) -> Result<(String, REG_VALUE_TYPE), String> {
        let mut kind = REG_VALUE_TYPE::default();
        let mut size = 0u32;
        // SAFETY: a size query with valid out pointers.
        let code =
            unsafe { RegQueryValueExW(key.0, name, None, Some(&mut kind), None, Some(&mut size)) };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok((String::new(), REG_EXPAND_SZ));
        }
        check(code, "Reading PATH")?;
        if kind != REG_SZ && kind != REG_EXPAND_SZ {
            return Err(format!("PATH has registry type {}, not a string", kind.0));
        }
        let mut data = vec![0u16; (size as usize).div_ceil(2)];
        // SAFETY: data holds at least size bytes.
        let code = unsafe {
            RegQueryValueExW(
                key.0,
                name,
                None,
                Some(&mut kind),
                Some(data.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        check(code, "Reading PATH")?;
        data.truncate(size as usize / 2);
        while data.last() == Some(&0) {
            data.pop();
        }
        String::from_utf16(&data)
            .map(|path| (path, kind))
            .map_err(|_| "PATH is not valid UTF-16".to_owned())
    }

    /// Tells Explorer the environment changed, so terminals started after this see the new PATH.
    pub fn announce() {
        // SAFETY: the string is a static wide literal that outlives the call.
        let _ = unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(w!("Environment").as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                5000,
                None,
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = r"C:\Users\me\AppData\Local\Draggy\bin";

    /// A PATH of about `len` characters made of distinct entries, with a `%VAR%` one and an empty one.
    fn long_path(len: usize) -> String {
        let mut path = String::from(r"%USERPROFILE%\.cargo\bin;;C:\Tools");
        let mut n = 0;
        while path.len() < len {
            path.push_str(&format!(r";C:\Program Files\Tool {n}\bin"));
            n += 1;
        }
        path
    }

    #[test]
    fn adds_at_the_end_once() {
        assert_eq!(with_dir("", DIR).as_deref(), Some(DIR));
        assert_eq!(with_dir(r"C:\a", DIR), Some(format!(r"C:\a;{DIR}")));
        assert_eq!(with_dir(r"C:\a;", DIR), Some(format!(r"C:\a;;{DIR}")));
        assert_eq!(with_dir(&format!(r"C:\a;{DIR}"), DIR), None);
        assert_eq!(
            with_dir(&format!(r"{}\;C:\a", DIR.to_uppercase()), DIR),
            None
        );
    }

    #[test]
    fn removes_only_its_own_entry() {
        assert_eq!(without_dir(r"C:\a;C:\b", DIR), None);
        assert_eq!(without_dir(DIR, DIR).as_deref(), Some(""));
        assert_eq!(
            without_dir(&format!(r"C:\a;{DIR};C:\b;"), DIR).as_deref(),
            Some(r"C:\a;C:\b;")
        );
        assert_eq!(
            without_dir(&format!(r"C:\a;;{DIR}"), DIR).as_deref(),
            Some(r"C:\a;")
        );
        assert_eq!(
            without_dir(&format!(r"{DIR};C:\a;{DIR}\"), DIR).as_deref(),
            Some(r"C:\a")
        );
    }

    /// Reads hooks.nsi and checks the add line is in POSTINSTALL after the last `${EndIf}`, so `/UPDATE`,
    /// `/S` and passive installs all run it; and the remove line is in PREUNINSTALL. The flag strings come
    /// from the `pub const` names `from_args` matches, so a renamed flag fails here.
    #[test]
    fn hooks_nsi_runs_the_path_step_on_every_install_and_uninstall() {
        const HOOKS: &str = include_str!("../nsis/hooks.nsi");
        let line = |flag: &str| {
            format!(r#"nsExec::ExecToLog '"$INSTDIR\${{MAINBINARYNAME}}.exe" {flag}'"#)
        };
        let body = |macro_name: &str| -> &str {
            let open = format!("!macro {macro_name}");
            let start = HOOKS
                .find(&open)
                .unwrap_or_else(|| panic!("{macro_name} not found in hooks.nsi"))
                + open.len();
            let after = &HOOKS[start..];
            let end = after
                .find("!macroend")
                .unwrap_or_else(|| panic!("{macro_name} has no !macroend"));
            &after[..end]
        };
        let post = body("NSIS_HOOK_POSTINSTALL");
        let add = line(ADD);
        let add_at = post
            .find(&add)
            .unwrap_or_else(|| panic!("POSTINSTALL has no `{add}`"));
        let last_endif = post.rfind("${EndIf}").expect("POSTINSTALL has no ${EndIf}");
        assert!(
            add_at > last_endif,
            "POSTINSTALL runs `{ADD}` inside an ${{If}} block, so /UPDATE or /S misses it"
        );

        let pre = body("NSIS_HOOK_PREUNINSTALL");
        let remove = line(REMOVE);
        assert!(pre.contains(&remove), "PREUNINSTALL has no `{remove}`");
    }

    #[test]
    fn refuses_a_folder_with_a_semicolon() {
        assert_eq!(one_entry(DIR), Ok(DIR));
        assert!(one_entry(r"D:\apps;tools\Draggy\bin").is_err());
    }

    #[test]
    fn long_paths_come_back_whole_after_an_install_and_an_uninstall() {
        for len in [500, 1_100, 8_300, 40_000] {
            for before in [long_path(len), long_path(len) + ";"] {
                let added = with_dir(&before, DIR).expect("added");
                assert_eq!(added, format!("{before};{DIR}"));
                assert_eq!(with_dir(&added, DIR), None);
                assert_eq!(without_dir(&added, DIR), Some(before), "length {len}");
            }
        }
    }

    /// Writes and edits a real REG_EXPAND_SZ over 8,191 characters in a throwaway key under HKCU\Software.
    #[cfg(windows)]
    #[test]
    fn edits_a_long_expandable_registry_value_in_place() {
        use windows::Win32::Foundation::ERROR_SUCCESS;
        use windows::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_ALL_ACCESS, REG_EXPAND_SZ, REG_OPTION_VOLATILE,
            REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegQueryValueExW,
            RegSetValueExW,
        };
        use windows::core::{HSTRING, PCWSTR};
        let parent = format!(r"Software\DraggyTest-{}", std::process::id());
        let subkey = format!(r"{parent}\cli-path");
        let name = HSTRING::from("Path");
        let before = long_path(9_000);
        let mut key = HKEY::default();
        // SAFETY: test-only registry calls with valid pointers on a key this test creates and deletes.
        unsafe {
            let created = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &HSTRING::from(&subkey),
                None,
                PCWSTR::null(),
                REG_OPTION_VOLATILE,
                KEY_ALL_ACCESS,
                None,
                &mut key,
                None,
            );
            assert_eq!(created, ERROR_SUCCESS);
            let bytes: Vec<u8> = before
                .encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect();
            assert_eq!(
                RegSetValueExW(key, &name, None, REG_EXPAND_SZ, Some(&bytes)),
                ERROR_SUCCESS
            );
        }
        let read_back = || {
            let mut kind = REG_VALUE_TYPE::default();
            let mut data = vec![0u16; 64 * 1024];
            let mut size = (data.len() * 2) as u32;
            // SAFETY: data holds size bytes.
            let read = unsafe {
                RegQueryValueExW(
                    key,
                    &name,
                    None,
                    Some(&mut kind),
                    Some(data.as_mut_ptr().cast()),
                    Some(&mut size),
                )
            };
            assert_eq!(read, ERROR_SUCCESS);
            data.truncate(size as usize / 2 - 1);
            (String::from_utf16(&data).expect("utf16"), kind)
        };
        assert_eq!(registry::edit(&subkey, "Path", DIR, true), Ok(true));
        assert_eq!(read_back(), (format!("{before};{DIR}"), REG_EXPAND_SZ));
        assert_eq!(registry::edit(&subkey, "Path", DIR, true), Ok(false));
        assert_eq!(registry::edit(&subkey, "Path", DIR, false), Ok(true));
        assert_eq!(read_back(), (before, REG_EXPAND_SZ));
        // SAFETY: closes the key this test opened and deletes the tree it created.
        unsafe {
            let _ = RegCloseKey(key);
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&parent));
        }
    }
}
