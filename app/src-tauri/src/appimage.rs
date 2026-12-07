//! AppImage CLI dispatch. When the user runs the symlink Settings installs
//! (`~/.local/bin/draggy` → `$APPIMAGE`), the AppImage's `AppRun` ends up invoking the Tauri
//! binary (`draggy-win`) as if it were asked for the CLI. We catch that early: if `ARGV0` was
//! `draggy` and `APPIMAGE` is set, we scrub the AppImage runtime's env pollution and `exec` the
//! real CLI next to us, so the GUI window never opens.

use std::ffi::{OsStr, OsString};

/// Pure scrub: given the full process env and the AppImage's `APPDIR`, return the env the CLI
/// should see. Drops `APPDIR` outright, drops every other var whose value points inside
/// `APPDIR`, and takes the `APPDIR/usr/share` entries out of `XDG_DATA_DIRS` while keeping the
/// host's own entries there.
pub fn scrubbed_env(env: Vec<(OsString, OsString)>, appdir: &OsStr) -> Vec<(OsString, OsString)> {
    let appdir_string = appdir.to_string_lossy().into_owned();
    env.into_iter()
        .filter_map(|(key, value)| scrub_one(key, value, &appdir_string))
        .collect()
}

fn scrub_one(key: OsString, value: OsString, appdir: &str) -> Option<(OsString, OsString)> {
    if key == "APPDIR" {
        return None;
    }
    if key == "XDG_DATA_DIRS" {
        let kept = scrub_xdg_data_dirs(&value, appdir);
        if kept.is_empty() {
            return None;
        }
        return Some((key, kept));
    }
    if value.to_string_lossy().contains(appdir) {
        return None;
    }
    Some((key, value))
}

/// Keep every path entry in `value` (colon-separated) that does not start with `appdir`. A path
/// of `$APPDIR` by itself matches too, so the host's `/usr/share:/usr/local/share` survives
/// unchanged while linuxdeploy's own `$APPDIR/usr/share` goes.
fn scrub_xdg_data_dirs(value: &OsStr, appdir: &str) -> OsString {
    let text = value.to_string_lossy();
    let mut kept: Vec<&str> = Vec::new();
    for entry in text.split(':') {
        if entry.is_empty() || starts_with_appdir(entry, appdir) {
            continue;
        }
        kept.push(entry);
    }
    OsString::from(kept.join(":"))
}

fn starts_with_appdir(entry: &str, appdir: &str) -> bool {
    if !entry.starts_with(appdir) {
        return false;
    }
    let rest = &entry[appdir.len()..];
    rest.is_empty() || rest.starts_with('/')
}

/// When this process is the AppImage's Tauri binary invoked as `draggy` through the symlink,
/// scrubs the AppImage runtime's env and execs the real CLI next to us, passing our own
/// arguments through. Returns `Some(FAILURE)` only when `exec` itself failed; on success this
/// function never returns. Returns `None` to let the normal GUI start on any other path: a
/// fresh app launch, a launch from the AppImage inside the mount, or a launch outside Linux.
#[cfg(target_os = "linux")]
pub fn dispatch_cli() -> Option<std::process::ExitCode> {
    use std::path::PathBuf;

    let appdir = std::env::var_os("APPDIR").filter(|value| !value.is_empty())?;
    // ARGV0 is set by the AppImage runtime to the name the user typed. The symlink's name is
    // `draggy`; launching the AppImage directly or from a desktop file gives the AppImage's own
    // basename (`draggy_3.0.19_amd64.AppImage`), so the GUI starts as usual.
    let argv0 = std::env::var_os("ARGV0")?;
    let invoked = std::path::Path::new(&argv0).file_name()?.to_os_string();
    if invoked != "draggy" {
        return None;
    }

    let exe = std::env::current_exe().ok()?;
    let sibling = exe.parent()?.join("draggy");
    if !sibling.is_file() {
        eprintln!(
            "draggy: no CLI next to {}; this AppImage build is incomplete",
            exe.display()
        );
        return Some(std::process::ExitCode::FAILURE);
    }
    let scrubbed = scrubbed_env(std::env::vars_os().collect(), &appdir);
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let error = draggy_tools::spawn::exec_replacing(&sibling, &args, Some(scrubbed));
    eprintln!(
        "draggy: could not run {}: {error}",
        PathBuf::from(&sibling).display()
    );
    Some(std::process::ExitCode::FAILURE)
}

/// Not Linux: never dispatches.
#[cfg(not(target_os = "linux"))]
pub fn dispatch_cli() -> Option<std::process::ExitCode> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs
            .iter()
            .map(|(name, value)| (OsString::from(*name), OsString::from(*value)))
            .collect()
    }

    fn names(env: &[(OsString, OsString)]) -> Vec<&OsStr> {
        env.iter().map(|(name, _)| name.as_os_str()).collect()
    }

    fn get<'a>(env: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsStr> {
        env.iter()
            .find_map(|(k, v)| (k == name).then_some(v.as_os_str()))
    }

    #[test]
    fn appdir_is_dropped_outright() {
        let scrubbed = scrubbed_env(
            env(&[("APPDIR", "/tmp/.mount_xyz"), ("HOME", "/home/me")]),
            OsStr::new("/tmp/.mount_xyz"),
        );
        assert_eq!(names(&scrubbed), [OsStr::new("HOME")]);
    }

    #[test]
    fn every_var_whose_value_points_inside_appdir_goes() {
        let scrubbed = scrubbed_env(
            env(&[
                ("APPDIR", "/tmp/.mount_x"),
                ("GTK_EXE_PREFIX", "/tmp/.mount_x/usr"),
                (
                    "GSETTINGS_SCHEMA_DIR",
                    "/tmp/.mount_x/usr/share/glib-2.0/schemas",
                ),
                ("GI_TYPELIB_PATH", "/tmp/.mount_x/usr/lib/girepository-1.0"),
                (
                    "GTK_IM_MODULE_FILE",
                    "/tmp/.mount_x/usr/lib/gtk-3.0/3.0.0/immodules.cache",
                ),
                (
                    "GDK_PIXBUF_MODULE_FILE",
                    "/tmp/.mount_x/usr/lib/.../loaders.cache",
                ),
                ("HOME", "/home/me"),
                ("PATH", "/usr/bin:/bin"),
                ("LANG", "en_US.UTF-8"),
            ]),
            OsStr::new("/tmp/.mount_x"),
        );
        assert_eq!(
            names(&scrubbed),
            [OsStr::new("HOME"), OsStr::new("PATH"), OsStr::new("LANG")]
        );
    }

    #[test]
    fn host_entries_in_xdg_data_dirs_survive() {
        // What linuxdeploy's hook sets: `$APPDIR/usr/share` prepended to the host's own dirs.
        let scrubbed = scrubbed_env(
            env(&[
                ("APPDIR", "/tmp/.mount_x"),
                (
                    "XDG_DATA_DIRS",
                    "/tmp/.mount_x/usr/share:/usr/share:/usr/local/share",
                ),
            ]),
            OsStr::new("/tmp/.mount_x"),
        );
        assert_eq!(
            get(&scrubbed, "XDG_DATA_DIRS"),
            Some(OsStr::new("/usr/share:/usr/local/share"))
        );
    }

    #[test]
    fn xdg_data_dirs_with_only_appdir_is_dropped() {
        let scrubbed = scrubbed_env(
            env(&[
                ("APPDIR", "/tmp/.mount_x"),
                ("XDG_DATA_DIRS", "/tmp/.mount_x/usr/share"),
            ]),
            OsStr::new("/tmp/.mount_x"),
        );
        assert!(get(&scrubbed, "XDG_DATA_DIRS").is_none());
    }

    #[test]
    fn appdir_as_a_prefix_is_matched_on_a_path_boundary_only() {
        // $APPDIR = /tmp/.mount_x. A different mount `/tmp/.mount_xyz` must not match.
        let scrubbed = scrubbed_env(
            env(&[
                ("APPDIR", "/tmp/.mount_x"),
                ("XDG_DATA_DIRS", "/tmp/.mount_xyz/usr/share:/usr/share"),
            ]),
            OsStr::new("/tmp/.mount_x"),
        );
        assert_eq!(
            get(&scrubbed, "XDG_DATA_DIRS"),
            Some(OsStr::new("/tmp/.mount_xyz/usr/share:/usr/share"))
        );
    }

    #[test]
    fn a_var_that_merely_mentions_appdir_in_its_value_is_still_dropped() {
        // Not an exact-prefix concern: the blanket "value contains $APPDIR" rule catches it.
        let scrubbed = scrubbed_env(
            env(&[
                ("APPDIR", "/tmp/.mount_x"),
                ("LD_LIBRARY_PATH", "/opt/lib:/tmp/.mount_x/usr/lib"),
            ]),
            OsStr::new("/tmp/.mount_x"),
        );
        assert!(get(&scrubbed, "LD_LIBRARY_PATH").is_none());
    }

    #[test]
    fn gtk_theme_set_by_the_hook_survives_because_it_has_no_appdir() {
        // Documented gap: the linuxdeploy hook sets GTK_THEME=Adwaita:light; it does not name a
        // path and the scrub leaves it alone. The design doc says this is accepted.
        let scrubbed = scrubbed_env(
            env(&[("APPDIR", "/tmp/.mount_x"), ("GTK_THEME", "Adwaita:dark")]),
            OsStr::new("/tmp/.mount_x"),
        );
        assert_eq!(
            get(&scrubbed, "GTK_THEME"),
            Some(OsStr::new("Adwaita:dark"))
        );
    }
}
