//! Settings > General > Command line tool: /usr/local/bin/draggy to the tool in Draggy.app, or ~/.local/bin/draggy
//! to the Linux AppImage. The Windows installer and the Linux packages put the tool on PATH themselves.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tauri::AppHandle;

use super::{IpcError, Registry};

pub fn register_all(registry: &mut Registry) {
    register!(registry, "cli:status" => status);
    register!(registry, "cli:install" => install);
    register!(registry, "cli:remove" => remove);
}

/// Where the link goes and what it points to.
struct Spot {
    link: PathBuf,
    target: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// The link is there and points to this copy of Draggy.
    Linked,
    /// Nothing is there, or a link an earlier Draggy made, which installing replaces.
    Free,
    /// Something that is not Draggy's, which is never touched.
    Taken,
    /// macOS runs the app from a temporary copy until it is moved out of Downloads, so a link would break.
    MoveApp,
}

#[cfg(target_os = "macos")]
const MAC_LINK: &str = "/usr/local/bin/draggy";

#[cfg(target_os = "macos")]
fn spot() -> Option<Spot> {
    let program = std::env::current_exe().ok()?.canonicalize().ok()?;
    let folder = program.parent()?;
    let target = folder.join("draggy");
    (folder.ends_with("Contents/MacOS") && target.is_file()).then(|| Spot {
        link: PathBuf::from(MAC_LINK),
        target,
    })
}

#[cfg(target_os = "linux")]
fn spot() -> Option<Spot> {
    let target = PathBuf::from(std::env::var_os("APPIMAGE")?);
    let home = PathBuf::from(std::env::var_os("HOME")?);
    (target.is_absolute() && std::env::var_os("APPDIR").is_some()).then(|| Spot {
        link: home.join(".local/bin/draggy"),
        target,
    })
}

#[cfg(windows)]
fn spot() -> Option<Spot> {
    None
}

fn state(spot: &Spot) -> State {
    if spot
        .target
        .components()
        .any(|part| part.as_os_str() == "AppTranslocation")
    {
        return State::MoveApp;
    }
    match std::fs::read_link(&spot.link) {
        Ok(to) if to == spot.target => State::Linked,
        Ok(to) if made_by_draggy(&to) => State::Free,
        Ok(_) => State::Taken,
        Err(_) if spot.link.symlink_metadata().is_err() => State::Free,
        Err(_) => State::Taken,
    }
}

/// A link to the tool in any Draggy.app, or to any Draggy AppImage, as after the app moved or was renamed.
fn made_by_draggy(to: &Path) -> bool {
    let name = to
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase());
    let appimage =
        name.is_some_and(|name| name.starts_with("draggy") && name.ends_with(".appimage"));
    appimage || to.ends_with("Contents/MacOS/draggy")
}

fn describe(spot: &Spot) -> Value {
    let state = match state(spot) {
        State::Linked => "linked",
        State::Free => "free",
        State::Taken => "taken",
        State::MoveApp => "moveApp",
    };
    let folder = spot.link.parent();
    let on_path = std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| Some(dir.as_path()) == folder));
    json!({ "state": state, "link": spot.link.to_string_lossy(), "onPath": on_path })
}

/// None where this build has nothing to link: Windows, the Linux packages and builds run from source.
async fn status(_app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(spot().map_or(Value::Null, |spot| describe(&spot)))
}

async fn install(_app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    change(true).await
}

async fn remove(_app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    change(false).await
}

/// `command` is what the user can run by hand instead, shown when the change fails or the password prompt is closed.
async fn change(link: bool) -> Result<Value, IpcError> {
    let spot =
        spot().ok_or_else(|| IpcError::Failed("There is no draggy command to link here".into()))?;
    let allowed = match state(&spot) {
        State::Free => link,
        State::Linked => true,
        State::Taken | State::MoveApp => false,
    };
    if !allowed {
        return Ok(json!({ "success": false }));
    }
    Ok(match apply(&spot, link).await {
        Ok(()) => json!({ "success": true }),
        Err(error) => json!({ "success": false, "error": error, "command": by_hand(&spot, link) }),
    })
}

/// The link changes through the system's password prompt; the error is None when the user closed it.
#[cfg(target_os = "macos")]
async fn apply(spot: &Spot, link: bool) -> Result<(), Option<String>> {
    let args = admin_args(link.then_some(spot.target.as_path()));
    let output = draggy_tools::spawn::exec_hidden("/usr/bin/osascript", &args, |_| {})
        .await
        .map_err(|error| Some(error.to_string()))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.success() {
        Ok(())
    } else if stderr.contains("(-128)") {
        Err(None)
    } else {
        Err(Some(stderr.trim().to_owned()))
    }
}

#[cfg(target_os = "linux")]
async fn apply(spot: &Spot, link: bool) -> Result<(), Option<String>> {
    let changed = || -> std::io::Result<()> {
        if spot.link.symlink_metadata().is_ok() {
            std::fs::remove_file(&spot.link)?;
        }
        if link {
            std::fs::create_dir_all(spot.link.parent().unwrap_or(Path::new("/")))?;
            std::os::unix::fs::symlink(&spot.target, &spot.link)?;
        }
        Ok(())
    };
    changed().map_err(|error| Some(error.to_string()))
}

#[cfg(windows)]
async fn apply(_spot: &Spot, _link: bool) -> Result<(), Option<String>> {
    Err(None)
}

/// osascript's arguments. The app's path is the script's argument, which `quoted form of` hands to the shell
/// quoted, so no character in a path can change the command that runs as root.
#[cfg(any(target_os = "macos", all(test, unix)))]
fn admin_args(target: Option<&Path>) -> Vec<std::ffi::OsString> {
    let shell = match target {
        Some(_) => {
            r#""/bin/mkdir -p /usr/local/bin && /bin/ln -sfh " & quoted form of (item 1 of argv) & " /usr/local/bin/draggy""#
        }
        None => r#""/bin/rm -f /usr/local/bin/draggy""#,
    };
    let script = format!("do shell script {shell} with administrator privileges");
    let mut args: Vec<std::ffi::OsString> = ["-e", "on run argv", "-e", &script, "-e", "end run"]
        .into_iter()
        .map(Into::into)
        .collect();
    args.extend(target.map(Into::into));
    args
}

/// The same change as shell commands to paste into a terminal.
fn by_hand(spot: &Spot, link: bool) -> String {
    let sudo = if cfg!(target_os = "macos") {
        "sudo "
    } else {
        ""
    };
    let link_path = quoted(&spot.link);
    match (link, spot.link.parent()) {
        (true, Some(folder)) => format!(
            "{sudo}mkdir -p {} && {sudo}ln -sf {} {link_path}",
            quoted(folder),
            quoted(&spot.target)
        ),
        _ => format!("{sudo}rm {link_path}"),
    }
}

/// One shell word, single-quoted.
fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const HOSTILE: &str =
        "/Users/ann/Apps/it's \"$(rm -rf ~)\" `id` \\ & | ;/Draggy.app/Contents/MacOS/draggy";

    fn spot_in(dir: &Path) -> Spot {
        Spot {
            link: dir.join("bin/draggy"),
            target: dir.join("Apps/draggy_3.0.19_amd64.AppImage"),
        }
    }

    #[test]
    fn the_link_is_ours_free_or_someone_elses() {
        let dir = tempfile::tempdir().expect("temp dir");
        let spot = spot_in(dir.path());
        std::fs::create_dir_all(dir.path().join("bin")).expect("mkdir");
        assert_eq!(state(&spot), State::Free);
        std::os::unix::fs::symlink(&spot.target, &spot.link).expect("link");
        assert_eq!(state(&spot), State::Linked);
        std::fs::remove_file(&spot.link).expect("rm");
        std::os::unix::fs::symlink("/old/Draggy.app/Contents/MacOS/draggy", &spot.link)
            .expect("link");
        assert_eq!(state(&spot), State::Free);
        std::fs::remove_file(&spot.link).expect("rm");
        std::os::unix::fs::symlink("/home/ann/Downloads/Draggy-3.0.18.AppImage", &spot.link)
            .expect("link");
        assert_eq!(state(&spot), State::Free);
        std::fs::remove_file(&spot.link).expect("rm");
        std::os::unix::fs::symlink("/usr/lib/other/draggy", &spot.link).expect("link");
        assert_eq!(state(&spot), State::Taken);
        std::fs::remove_file(&spot.link).expect("rm");
        std::fs::write(&spot.link, "#!/bin/sh\n").expect("a program of the user's own");
        assert_eq!(state(&spot), State::Taken);
    }

    #[test]
    fn an_app_run_from_its_temporary_copy_asks_to_be_moved_first() {
        let spot = Spot {
            link: PathBuf::from("/usr/local/bin/draggy"),
            target: PathBuf::from(
                "/private/var/folders/x/AppTranslocation/1A2B/d/Draggy.app/Contents/MacOS/draggy",
            ),
        };
        assert_eq!(state(&spot), State::MoveApp);
    }

    #[test]
    fn a_path_reaches_the_root_shell_only_as_a_quoted_argument() {
        let target = Path::new(HOSTILE);
        let args = admin_args(Some(target));
        assert_eq!(
            args.last().map(|arg| arg.as_os_str()),
            Some(target.as_os_str())
        );
        let script: Vec<_> = args[..args.len() - 1]
            .iter()
            .map(|arg| arg.to_string_lossy())
            .collect();
        assert!(
            script
                .iter()
                .all(|line| !line.contains("rm -rf ~") && !line.contains("Apps"))
        );
        assert!(
            script
                .iter()
                .any(|line| line.contains("quoted form of (item 1 of argv)"))
        );
        let removal = admin_args(None);
        assert_eq!(removal.len(), 6);
        assert!(
            removal[3]
                .to_string_lossy()
                .contains("/bin/rm -f /usr/local/bin/draggy")
        );
    }

    #[test]
    fn the_command_to_paste_quotes_every_path() {
        let spot = Spot {
            link: PathBuf::from("/home/ann/.local/bin/draggy"),
            target: PathBuf::from("/home/ann/it's here/draggy.AppImage"),
        };
        let command = by_hand(&spot, true);
        assert!(command.ends_with(
            r"ln -sf '/home/ann/it'\''s here/draggy.AppImage' '/home/ann/.local/bin/draggy'"
        ));
        assert!(command.contains("mkdir -p '/home/ann/.local/bin' && "));
        assert!(by_hand(&spot, false).ends_with("rm '/home/ann/.local/bin/draggy'"));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn the_appimage_link_is_made_in_a_new_folder_replaced_and_removed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let spot = spot_in(dir.path());
        apply(&spot, true).await.expect("linked");
        assert_eq!(std::fs::read_link(&spot.link).expect("a link"), spot.target);
        assert_eq!(state(&spot), State::Linked);
        apply(&spot, true).await.expect("linked again");
        apply(&spot, false).await.expect("removed");
        assert!(spot.link.symlink_metadata().is_err());
        assert!(dir.path().join("bin").is_dir());
    }
}
