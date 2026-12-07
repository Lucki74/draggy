//! The Linux AppImage as the `draggy` command. Settings links ~/.local/bin/draggy to the AppImage, and an AppImage
//! started under that name runs the bundled tool in place of the app.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Runs the bundled `draggy` when the AppImage was started as `draggy`. Returns only when it was not, or the tool
/// could not start.
pub fn run_cli() -> Option<ExitCode> {
    let (program, env) = cli_launch(std::env::vars_os().collect())?;
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let error = draggy_tools::spawn::exec_replacing(&program, &args, &env);
    eprintln!("draggy: could not start {}: {error}", program.display());
    Some(ExitCode::FAILURE)
}

/// The tool and its environment, when `ARGV0`, which the AppImage runtime sets, ends in `draggy` and the AppImage
/// file itself is not named `draggy`, so an AppImage saved as `draggy` still opens the app.
fn cli_launch(vars: Vec<(OsString, OsString)>) -> Option<(PathBuf, Vec<(OsString, OsString)>)> {
    let var = |name: &str| {
        vars.iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    };
    let started_as = Path::new(var("ARGV0")?).file_name()?;
    let file_name = Path::new(var("APPIMAGE")?).file_name()?;
    if started_as != "draggy" || file_name == "draggy" {
        return None;
    }
    let appdir = PathBuf::from(var("APPDIR")?);
    let env = vars
        .iter()
        .filter(|(key, _)| {
            !["APPDIR", "APPIMAGE", "ARGV0", "OWD"].contains(&key.to_str().unwrap_or(""))
        })
        .filter_map(|(key, value)| Some((key.clone(), outside(value, &appdir)?)))
        .collect();
    Some((appdir.join("usr/bin/draggy"), env))
}

/// `value` without the `:`-separated parts inside the AppImage, which AppRun's hooks add for the app's GTK and
/// GStreamer. Commands the tool runs get the user's own `PATH` and library paths. None when nothing is left.
fn outside(value: &OsString, appdir: &Path) -> Option<OsString> {
    let inside = |part: &[u8]| Path::new(std::ffi::OsStr::from_bytes(part)).starts_with(appdir);
    let parts: Vec<&[u8]> = value.as_bytes().split(|byte| *byte == b':').collect();
    if !parts.iter().any(|part| inside(part)) {
        return Some(value.clone());
    }
    let kept: Vec<&[u8]> = parts.into_iter().filter(|part| !inside(part)).collect();
    (!kept.is_empty()).then(|| OsString::from_vec(kept.join(&b':')))
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPDIR: &str = "/tmp/.mount_draggyAb12";

    fn vars(list: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        list.iter()
            .map(|(key, value)| (OsString::from(key), OsString::from(value)))
            .collect()
    }

    fn get<'a>(env: &'a [(OsString, OsString)], name: &str) -> Option<&'a str> {
        env.iter()
            .find(|(key, _)| key == name)
            .and_then(|(_, value)| value.to_str())
    }

    fn appimage(argv0: &str) -> Vec<(OsString, OsString)> {
        vars(&[
            ("APPIMAGE", "/home/ann/Apps/draggy_3.0.19_amd64.AppImage"),
            ("APPDIR", APPDIR),
            ("ARGV0", argv0),
            ("OWD", "/home/ann/project"),
            ("HOME", "/home/ann"),
            (
                "PATH",
                "/tmp/.mount_draggyAb12/usr/bin:/home/ann/.local/bin:/usr/bin:/bin",
            ),
            ("LD_LIBRARY_PATH", "/tmp/.mount_draggyAb12/usr/lib"),
            (
                "XDG_DATA_DIRS",
                "/tmp/.mount_draggyAb12/usr/share:/usr/local/share:/usr/share",
            ),
            ("GTK_EXE_PREFIX", "/tmp/.mount_draggyAb12/usr"),
            (
                "GST_PLUGIN_SYSTEM_PATH_1_0",
                "/tmp/.mount_draggyAb12/usr/lib/gstreamer-1.0",
            ),
            ("DISPLAY", ":0"),
            ("NEAR", "/tmp/.mount_draggyAb12x/bin"),
        ])
    }

    #[test]
    fn started_as_draggy_it_runs_the_bundled_tool_with_the_users_own_paths() {
        for argv0 in ["draggy", "/home/ann/.local/bin/draggy"] {
            let (program, env) = cli_launch(appimage(argv0)).expect("the tool");
            assert_eq!(program, Path::new(APPDIR).join("usr/bin/draggy"));
            assert_eq!(
                get(&env, "PATH"),
                Some("/home/ann/.local/bin:/usr/bin:/bin")
            );
            assert_eq!(
                get(&env, "XDG_DATA_DIRS"),
                Some("/usr/local/share:/usr/share")
            );
            for gone in [
                "LD_LIBRARY_PATH",
                "GTK_EXE_PREFIX",
                "GST_PLUGIN_SYSTEM_PATH_1_0",
                "APPDIR",
                "APPIMAGE",
                "ARGV0",
                "OWD",
            ] {
                assert_eq!(get(&env, gone), None, "{gone}");
            }
            assert_eq!(get(&env, "HOME"), Some("/home/ann"));
            assert_eq!(get(&env, "DISPLAY"), Some(":0"));
            assert_eq!(get(&env, "NEAR"), Some("/tmp/.mount_draggyAb12x/bin"));
        }
    }

    #[test]
    fn the_app_starts_under_any_other_name_or_outside_an_appimage() {
        for argv0 in [
            "/home/ann/Apps/draggy_3.0.19_amd64.AppImage",
            "draggy-win",
            "Draggy",
        ] {
            assert!(cli_launch(appimage(argv0)).is_none(), "{argv0}");
        }
        let packaged = vars(&[("ARGV0", "draggy"), ("PATH", "/usr/bin")]);
        assert!(cli_launch(packaged).is_none());
    }

    #[test]
    fn an_appimage_file_named_draggy_opens_the_app() {
        let mut renamed = appimage("/home/ann/.local/bin/draggy");
        for (key, value) in &mut renamed {
            if key == "APPIMAGE" {
                *value = OsString::from("/home/ann/.local/bin/draggy");
            }
        }
        assert!(cli_launch(renamed).is_none());
    }
}
