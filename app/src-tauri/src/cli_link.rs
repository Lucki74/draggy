//! The "Command line tool" row, used on macOS and in Linux AppImage builds. macOS links
//! `/usr/local/bin/draggy` to the `draggy` program inside the running `.app`, made and removed
//! through the system's administrator prompt, as VS Code installs its `code` command. AppImage
//! links `~/.local/bin/draggy` to the AppImage file itself, pure user-space: no prompt, no root.
//! One state machine (`Missing`, `Linked`, `Stale`, `Taken`), parameterised by link path and target.

use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::Serialize;

/// macOS: where the link goes. `/usr/local/bin` is on the default PATH of every macOS shell.
pub const MAC_LINK: &str = "/usr/local/bin/draggy";

/// AppImage: where the link goes. `~/.local/bin` is on PATH by default on Fedora; Ubuntu's
/// `~/.profile` adds it only when it existed at login.
pub fn appimage_link_from_home(home: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let home = home.filter(|value| !value.is_empty())?;
    Some(PathBuf::from(home).join(".local/bin/draggy"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn appimage_link() -> Option<PathBuf> {
    appimage_link_from_home(std::env::var_os("HOME").as_deref())
}

/// macOS: arguments are the program, the link, the prompt text. Paths reach the shell only through
/// `quoted form of`. The test before `ln` refuses anything but a link; a file placed between the
/// test and `ln` is still replaced.
const INSTALL: &str = r#"on run argv
	set {cliPath, linkPath, promptText} to argv
	set AppleScript's text item delimiters to "/"
	set linkDir to (text items 1 thru -2 of linkPath) as text
	do shell script "/bin/mkdir -p " & quoted form of linkDir & " && { [ -L " & quoted form of linkPath & " ] || [ ! -e " & quoted form of linkPath & " ]; } && /bin/ln -sfh " & quoted form of cliPath & " " & quoted form of linkPath with prompt promptText with administrator privileges
end run"#;

/// macOS: arguments are the link, the prompt text. Removes the path only while it is a link.
const REMOVE: &str = r#"on run argv
	set {linkPath, promptText} to argv
	do shell script "[ -L " & quoted form of linkPath & " ] && /bin/rm " & quoted form of linkPath with prompt promptText with administrator privileges
end run"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Link {
    Missing,
    /// Leads to this app's program (macOS) or to this AppImage file (AppImage).
    Linked,
    /// Leads to `draggy` in some other Draggy app bundle or AppImage, or to one that is gone.
    Stale,
    /// A file, a folder, or a link to something that is not Draggy's: left alone.
    Taken,
}

/// Why this app cannot be linked to. AppImage never sets this: the running process itself is
/// always a valid target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Blocked {
    /// Gatekeeper runs the app from a random read-only copy that goes away, so a link to it
    /// would break.
    Translocated,
    /// Not running from an app bundle that carries the program, as in a build from source.
    NoProgram,
}

/// What the row shows, read from disk each time.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub link: Link,
    /// The link's target, for a stale or taken link.
    pub target: Option<String>,
    pub blocked: Option<Blocked>,
    pub error: Option<String>,
    /// AppImage builds only: Install succeeded but `~/.local/bin` is not on the app's own PATH,
    /// so new terminals opened before the next login will not find `draggy` yet. Always `false`
    /// on macOS, where `/usr/local/bin` is on every shell's default PATH.
    pub not_on_path: bool,
    /// Where the link lives on this computer. `/usr/local/bin/draggy` on macOS,
    /// `$HOME/.local/bin/draggy` on AppImage; the UI shows it in state lines so the user knows
    /// which path is in play without the string having to hard-code either.
    pub link_path: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Install,
    Remove,
}

/// Which link the row controls and how it is changed.
#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    /// macOS: one privileged step per change via `osascript`.
    Mac {
        link: PathBuf,
        /// The `draggy` program inside this app's bundle, or why there is none.
        program: Result<PathBuf, Blocked>,
    },
    /// AppImage: plain user-space symlink to `$APPIMAGE`.
    AppImage { link: PathBuf, appimage: PathBuf },
}

impl Mode {
    pub fn link(&self) -> &Path {
        match self {
            Mode::Mac { link, .. } | Mode::AppImage { link, .. } => link,
        }
    }

    fn blocked(&self) -> Option<Blocked> {
        match self {
            Mode::Mac {
                program: Err(reason),
                ..
            } => Some(*reason),
            _ => None,
        }
    }
}

/// The one step that runs with administrator rights: a fixed script and its arguments.
#[derive(Debug, PartialEq, Eq)]
pub struct Privileged {
    pub script: &'static str,
    pub args: Vec<OsString>,
}

/// What `apply` has to do for a change, or `Nothing` when the state refuses it.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// macOS: run `osascript` with this script and these arguments.
    MacPrivileged(Privileged),
    /// AppImage: create `link` as a symlink pointing at `target`. Creates the parent folder.
    AppImageInstall {
        link: PathBuf,
        target: PathBuf,
    },
    /// Delete the link. Shared between modes; checked beforehand that it IS a symlink.
    LinkRemove {
        link: PathBuf,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Cancelled,
    Failed(String),
}

/// The `draggy` program next to `exe`, the app's own resolved path, when that is inside an app bundle.
pub fn program_in_bundle(exe: &Path) -> Result<PathBuf, Blocked> {
    if exe.iter().any(|part| part == "AppTranslocation") {
        return Err(Blocked::Translocated);
    }
    let program = exe.with_file_name("draggy");
    if is_bundle_program(&program) && program.is_file() {
        Ok(program)
    } else {
        Err(Blocked::NoProgram)
    }
}

/// `<name>.app/Contents/MacOS/draggy`, the only place a Draggy app keeps the program.
fn is_bundle_program(path: &Path) -> bool {
    let parts: Vec<_> = path.iter().rev().take(4).collect();
    matches!(parts.as_slice(), [name, macos, contents, bundle]
        if *name == "draggy" && *macos == "MacOS" && *contents == "Contents"
            && Path::new(bundle).extension().is_some_and(|ext| ext == "app"))
}

/// True when the symlink target's file name looks like a Draggy AppImage: `draggy*.AppImage`,
/// case-insensitive.
fn is_appimage_name(target: &Path) -> bool {
    let Some(name) = target.file_name().and_then(|value| value.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    lower.starts_with("draggy") && lower.ends_with(".appimage")
}

/// What is at the link now, measured against the mode's expected target. Shared between macOS
/// and AppImage; the difference is which paths `Linked` and `Stale` recognise, decided here.
pub fn read(mode: &Mode) -> (Link, Option<String>) {
    let link = mode.link();
    let meta = match fs::symlink_metadata(link) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return (Link::Missing, None),
        Err(_) => return (Link::Taken, None),
    };
    if !meta.file_type().is_symlink() {
        return (Link::Taken, None);
    }
    let Ok(target) = fs::read_link(link) else {
        return (Link::Taken, None);
    };
    let shown = Some(target.to_string_lossy().into_owned());
    match mode {
        Mode::Mac { program, .. } => {
            let same = |program: &Path| {
                let ends = (fs::canonicalize(link), fs::canonicalize(program));
                matches!(ends, (Ok(a), Ok(b)) if a == b)
            };
            if program.as_deref().is_ok_and(same) {
                (Link::Linked, None)
            } else if is_bundle_program(&link.parent().unwrap_or(Path::new("/")).join(&target)) {
                (Link::Stale, shown)
            } else {
                (Link::Taken, shown)
            }
        }
        Mode::AppImage { appimage, .. } => {
            // A moved or missing AppImage leaves a symlink pointing somewhere `canonicalize`
            // cannot resolve. That is Stale when the name still looks like a Draggy AppImage.
            if target == *appimage {
                (Link::Linked, None)
            } else if is_appimage_name(&target) {
                (Link::Stale, shown)
            } else {
                (Link::Taken, shown)
            }
        }
    }
}

/// The step `apply` has to run for `change`, or `Nothing` when the state refuses it: an install
/// never replaces what is not Draggy's link, and needs a program that will stay where it is.
pub fn plan(change: Change, mode: &Mode, prompt: &str) -> Step {
    let (state, _) = read(mode);
    match (change, state, mode) {
        (
            Change::Install,
            Link::Missing | Link::Stale,
            Mode::Mac {
                link,
                program: Ok(program),
            },
        ) => Step::MacPrivileged(Privileged {
            script: INSTALL,
            args: vec![program.into(), link.into(), prompt.into()],
        }),
        (Change::Remove, Link::Linked | Link::Stale, Mode::Mac { link, .. }) => {
            Step::MacPrivileged(Privileged {
                script: REMOVE,
                args: vec![link.into(), prompt.into()],
            })
        }
        (Change::Install, Link::Missing | Link::Stale, Mode::AppImage { link, appimage }) => {
            Step::AppImageInstall {
                link: link.clone(),
                target: appimage.clone(),
            }
        }
        (Change::Remove, Link::Linked | Link::Stale, Mode::AppImage { link, .. }) => {
            Step::LinkRemove { link: link.clone() }
        }
        _ => Step::Nothing,
    }
}

/// osascript's answer. Cancelling the prompt is error -128, which leaves things as they were.
pub fn outcome(success: bool, stderr: &str) -> Outcome {
    if success {
        Outcome::Done
    } else if stderr.contains("(-128)") {
        Outcome::Cancelled
    } else {
        Outcome::Failed(stderr.trim().to_owned())
    }
}

/// Runs a script through osascript, which shows the administrator prompt.
pub async fn run(script: &str, script_args: Vec<OsString>) -> Outcome {
    let mut args: Vec<OsString> = vec!["-e".into(), script.into()];
    args.extend(script_args);
    match draggy_tools::spawn::exec_hidden("/usr/bin/osascript", &args, |_| {}).await {
        Ok(done) => outcome(
            done.status.success(),
            &String::from_utf8_lossy(&done.stderr),
        ),
        Err(error) => Outcome::Failed(error.to_string()),
    }
}

/// Creates `link` as a symlink to `target`, making the parent folder when it is missing. Refuses
/// to touch anything that is not a link (D1); an existing symlink at `link` is replaced.
fn appimage_install(link: &Path, target: &Path) -> Outcome {
    if let Some(parent) = link.parent()
        && let Err(error) = fs::create_dir_all(parent)
    {
        return Outcome::Failed(error.to_string());
    }
    // Replace only a symlink. `plan` returns Nothing for anything else, but a race between read
    // and this call would still see a file put there meanwhile.
    if let Ok(meta) = fs::symlink_metadata(link) {
        if !meta.file_type().is_symlink() {
            return Outcome::Failed(format!("{} is not a link", link.display()));
        }
        if let Err(error) = fs::remove_file(link) {
            return Outcome::Failed(error.to_string());
        }
    }
    match std::os::unix::fs::symlink(target, link) {
        Ok(()) => Outcome::Done,
        Err(error) => Outcome::Failed(error.to_string()),
    }
}

fn link_remove(link: &Path) -> Outcome {
    match fs::symlink_metadata(link) {
        Ok(meta) if meta.file_type().is_symlink() => match fs::remove_file(link) {
            Ok(()) => Outcome::Done,
            Err(error) => Outcome::Failed(error.to_string()),
        },
        _ => Outcome::Done,
    }
}

/// This app's macOS program, from the resolved path of the running executable.
#[cfg(target_os = "macos")]
fn mac_program() -> Result<PathBuf, Blocked> {
    let exe = std::env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|_| Blocked::NoProgram)?;
    program_in_bundle(&exe)
}

/// The mode this build runs under, or None when the row does not apply (Linux .deb/.rpm, Windows).
#[cfg(target_os = "macos")]
pub fn current_mode() -> Option<Mode> {
    Some(Mode::Mac {
        link: PathBuf::from(MAC_LINK),
        program: mac_program(),
    })
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn current_mode() -> Option<Mode> {
    let appimage = std::env::var_os("APPIMAGE").filter(|value| !value.is_empty())?;
    let link = appimage_link()?;
    Some(Mode::AppImage {
        link,
        appimage: PathBuf::from(appimage),
    })
}

/// True when `dir` is listed in `path` (case-sensitive on Linux).
pub fn dir_on_path(dir: &Path, path: Option<&std::ffi::OsStr>) -> bool {
    let Some(path) = path else { return false };
    std::env::split_paths(&path).any(|entry| entry == dir)
}

/// True when the AppImage's link's parent folder is on `path`: a quick check the UI uses to
/// decide whether to suggest signing out and back in after an Install.
fn link_parent_on_path(mode: &Mode, path: Option<&std::ffi::OsStr>) -> bool {
    match mode.link().parent() {
        Some(parent) => dir_on_path(parent, path),
        None => true,
    }
}

fn current_path() -> Option<std::ffi::OsString> {
    std::env::var_os("PATH")
}

fn report_from(mode: Mode, error: Option<String>) -> Report {
    let (link_state, target) = read(&mode);
    let not_on_path = matches!(&mode, Mode::AppImage { .. })
        && !link_parent_on_path(&mode, current_path().as_deref());
    let link_path = mode.link().to_string_lossy().into_owned();
    Report {
        link: link_state,
        target,
        blocked: mode.blocked(),
        error,
        not_on_path,
        link_path,
    }
}

/// The row's state now.
pub fn report() -> Option<Report> {
    Some(report_from(current_mode()?, None))
}

/// Installs or removes the link, then reads the state again.
pub async fn apply(change: Change, prompt: &str) -> Option<Report> {
    let mode = current_mode()?;
    let step = plan(change, &mode, prompt);
    let error = match step {
        Step::MacPrivileged(step) => match run(step.script, step.args).await {
            Outcome::Failed(message) => Some(message),
            Outcome::Done | Outcome::Cancelled => None,
        },
        Step::AppImageInstall { link, target } => match appimage_install(&link, &target) {
            Outcome::Failed(message) => Some(message),
            Outcome::Done | Outcome::Cancelled => None,
        },
        Step::LinkRemove { link } => match link_remove(&link) {
            Outcome::Failed(message) => Some(message),
            Outcome::Done | Outcome::Cancelled => None,
        },
        Step::Nothing => None,
    };
    Some(report_from(mode, error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A fake `<name>.app` under `root` with the app's executable and `draggy` in `Contents/MacOS`.
    fn bundle(root: &Path, name: &str) -> PathBuf {
        let macos = root.join(name).join("Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();
        fs::write(macos.join("draggy-win"), "").unwrap();
        fs::write(macos.join("draggy"), "").unwrap();
        macos.join("draggy")
    }

    fn mac_mode(link: PathBuf, program: Result<PathBuf, Blocked>) -> Mode {
        Mode::Mac { link, program }
    }

    fn appimage_mode(link: PathBuf, appimage: PathBuf) -> Mode {
        Mode::AppImage { link, appimage }
    }

    #[test]
    fn the_program_comes_from_the_bundle_the_app_runs_from() {
        let dir = tempfile::tempdir().unwrap();
        let program = bundle(dir.path(), "Draggy.app");
        let exe = program.with_file_name("draggy-win");
        assert_eq!(program_in_bundle(&exe), Ok(program));

        let downloads = bundle(
            &dir.path().join("Downloads/it's a \"$(x)\" `y` \\ z\n"),
            "Draggy.app",
        );
        assert_eq!(
            program_in_bundle(&downloads.with_file_name("draggy-win")),
            Ok(downloads)
        );
    }

    #[test]
    fn a_translocated_app_or_a_build_from_source_cannot_be_linked() {
        let translocated = Path::new(
            "/private/var/folders/x/T/AppTranslocation/0A1B/d/Draggy.app/Contents/MacOS/draggy-win",
        );
        assert_eq!(program_in_bundle(translocated), Err(Blocked::Translocated));

        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("draggy"), "").unwrap();
        assert_eq!(
            program_in_bundle(&dir.path().join("draggy-win")),
            Err(Blocked::NoProgram)
        );

        let program = bundle(dir.path(), "Draggy.app");
        fs::remove_file(&program).unwrap();
        assert_eq!(
            program_in_bundle(&program.with_file_name("draggy-win")),
            Err(Blocked::NoProgram)
        );
    }

    #[test]
    fn the_state_comes_from_what_is_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let program = bundle(dir.path(), "Draggy.app");
        let other = bundle(dir.path(), "Draggy 2.app");
        let link = dir.path().join("draggy");
        let mode = mac_mode(link.clone(), Ok(program.clone()));
        assert_eq!(read(&mode), (Link::Missing, None));

        symlink(&program, &link).unwrap();
        assert_eq!(read(&mode), (Link::Linked, None));
        let no_program = mac_mode(link.clone(), Err(Blocked::NoProgram));
        assert_eq!(read(&no_program).0, Link::Stale);

        fs::remove_file(&link).unwrap();
        symlink(&other, &link).unwrap();
        assert_eq!(
            read(&mode),
            (Link::Stale, Some(other.to_string_lossy().into()))
        );

        let gone = dir.path().join("Old/Draggy.app/Contents/MacOS/draggy");
        fs::remove_file(&link).unwrap();
        symlink(&gone, &link).unwrap();
        assert_eq!(read(&mode).0, Link::Stale);

        fs::remove_file(&link).unwrap();
        symlink("/opt/homebrew/bin/draggy", &link).unwrap();
        assert_eq!(
            read(&mode),
            (Link::Taken, Some("/opt/homebrew/bin/draggy".into()))
        );

        fs::remove_file(&link).unwrap();
        fs::write(&link, "#!/bin/sh\n").unwrap();
        assert_eq!(read(&mode), (Link::Taken, None));
    }

    #[test]
    fn install_never_replaces_what_is_not_draggys_link() {
        let dir = tempfile::tempdir().unwrap();
        let program = bundle(dir.path(), "Draggy.app");
        let link = dir.path().join("draggy");
        let mode = mac_mode(link.clone(), Ok(program.clone()));

        let Step::MacPrivileged(step) = plan(Change::Install, &mode, "why") else {
            panic!("expected privileged install step");
        };
        assert_eq!(step.script, INSTALL);
        assert_eq!(step.args, args(&[&program, &link, Path::new("why")]));
        assert_eq!(plan(Change::Remove, &mode, "why"), Step::Nothing);
        let no_program = mac_mode(link.clone(), Err(Blocked::NoProgram));
        assert_eq!(plan(Change::Install, &no_program, "why"), Step::Nothing);

        fs::write(&link, "").unwrap();
        assert_eq!(plan(Change::Install, &mode, "why"), Step::Nothing);
        assert_eq!(plan(Change::Remove, &mode, "why"), Step::Nothing);
        fs::remove_file(&link).unwrap();
        symlink("/usr/bin/true", &link).unwrap();
        assert_eq!(plan(Change::Install, &mode, "why"), Step::Nothing);
        assert_eq!(plan(Change::Remove, &mode, "why"), Step::Nothing);
    }

    #[test]
    fn remove_takes_only_a_link_to_a_draggy_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let program = bundle(dir.path(), "Draggy.app");
        let link = dir.path().join("draggy");
        symlink(&program, &link).unwrap();
        let mode = mac_mode(link.clone(), Ok(program.clone()));
        assert_eq!(plan(Change::Install, &mode, "why"), Step::Nothing);
        let Step::MacPrivileged(step) = plan(Change::Remove, &mode, "why") else {
            panic!("expected privileged remove step");
        };
        assert_eq!(step.script, REMOVE);
        assert_eq!(step.args, args(&[&link, Path::new("why")]));

        fs::remove_file(&link).unwrap();
        symlink(dir.path().join("Gone.app/Contents/MacOS/draggy"), &link).unwrap();
        assert!(matches!(
            plan(Change::Install, &mode, "why"),
            Step::MacPrivileged(_)
        ));
        let no_program = mac_mode(link, Err(Blocked::NoProgram));
        assert!(matches!(
            plan(Change::Remove, &no_program, "why"),
            Step::MacPrivileged(_)
        ));
    }

    #[test]
    fn cancelling_the_prompt_is_not_an_error() {
        let cancelled = "0:250: execution error: User canceled. (-128)\n";
        assert_eq!(outcome(false, cancelled), Outcome::Cancelled);
        assert_eq!(outcome(true, ""), Outcome::Done);
        assert_eq!(
            outcome(
                false,
                "execution error: The command exited with a non-zero status. (1)\n"
            ),
            Outcome::Failed(
                "execution error: The command exited with a non-zero status. (1)".into()
            )
        );
    }

    #[test]
    fn the_scripts_are_privileged_and_take_paths_only_as_arguments() {
        for script in [INSTALL, REMOVE] {
            assert_eq!(script.matches(PRIVILEGED).count(), 1);
            assert!(script.starts_with("on run argv\n"));
        }
    }

    const PRIVILEGED: &str = " with prompt promptText with administrator privileges";

    fn args(paths: &[&Path]) -> Vec<OsString> {
        paths
            .iter()
            .map(|path| path.as_os_str().to_owned())
            .collect()
    }

    #[test]
    fn appimage_state_tracks_the_running_appimage_file() {
        let dir = tempfile::tempdir().unwrap();
        let appimage = dir.path().join("draggy_3.0.19_amd64.AppImage");
        fs::write(&appimage, "").unwrap();
        let link = dir.path().join("bin/draggy");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        let mode = appimage_mode(link.clone(), appimage.clone());

        assert_eq!(read(&mode), (Link::Missing, None));

        symlink(&appimage, &link).unwrap();
        assert_eq!(read(&mode), (Link::Linked, None));

        // Another Draggy AppImage: Stale, including a moved one whose target no longer resolves.
        fs::remove_file(&link).unwrap();
        let moved = dir.path().join("Downloads/Draggy-latest.AppImage");
        symlink(&moved, &link).unwrap();
        assert_eq!(
            read(&mode),
            (Link::Stale, Some(moved.to_string_lossy().into()))
        );

        // Case-insensitive name match: lowercase extension counts.
        fs::remove_file(&link).unwrap();
        let lower = dir.path().join("draggy.appimage");
        symlink(&lower, &link).unwrap();
        assert_eq!(read(&mode).0, Link::Stale);

        // A link to a program that is not an AppImage: Taken.
        fs::remove_file(&link).unwrap();
        symlink("/opt/homebrew/bin/draggy", &link).unwrap();
        assert_eq!(
            read(&mode),
            (Link::Taken, Some("/opt/homebrew/bin/draggy".into()))
        );

        // A regular file is Taken too.
        fs::remove_file(&link).unwrap();
        fs::write(&link, "").unwrap();
        assert_eq!(read(&mode), (Link::Taken, None));
    }

    #[test]
    fn appimage_install_makes_the_parent_folder_and_the_link() {
        let dir = tempfile::tempdir().unwrap();
        let appimage = dir.path().join("Draggy.AppImage");
        fs::write(&appimage, "").unwrap();
        let link = dir.path().join("bin/draggy");
        let mode = appimage_mode(link.clone(), appimage.clone());

        let Step::AppImageInstall {
            link: planned,
            target,
        } = plan(Change::Install, &mode, "unused")
        else {
            panic!("expected AppImage install step");
        };
        assert_eq!(planned, link);
        assert_eq!(target, appimage);

        let outcome = appimage_install(&link, &appimage);
        assert_eq!(outcome, Outcome::Done);
        assert_eq!(fs::read_link(&link).unwrap(), appimage);
        assert_eq!(read(&mode), (Link::Linked, None));
    }

    #[test]
    fn appimage_install_repairs_a_stale_link() {
        let dir = tempfile::tempdir().unwrap();
        let appimage = dir.path().join("Draggy.AppImage");
        fs::write(&appimage, "").unwrap();
        let link = dir.path().join("bin/draggy");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        let stale = dir.path().join("Draggy-old.AppImage");
        symlink(&stale, &link).unwrap();
        let mode = appimage_mode(link.clone(), appimage.clone());

        assert_eq!(read(&mode).0, Link::Stale);
        let outcome = appimage_install(&link, &appimage);
        assert_eq!(outcome, Outcome::Done);
        assert_eq!(fs::read_link(&link).unwrap(), appimage);
    }

    #[test]
    fn appimage_install_refuses_a_file_that_is_not_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let appimage = dir.path().join("Draggy.AppImage");
        fs::write(&appimage, "").unwrap();
        let link = dir.path().join("bin/draggy");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        fs::write(&link, "mine").unwrap();
        let mode = appimage_mode(link.clone(), appimage.clone());

        assert_eq!(plan(Change::Install, &mode, "unused"), Step::Nothing);
        // Even if a caller skipped plan, the install itself refuses non-links.
        let outcome = appimage_install(&link, &appimage);
        assert!(matches!(outcome, Outcome::Failed(_)));
        assert_eq!(fs::read_to_string(&link).unwrap(), "mine");
    }

    #[test]
    fn appimage_remove_takes_only_the_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let appimage = dir.path().join("Draggy.AppImage");
        fs::write(&appimage, "").unwrap();
        let link = dir.path().join("bin/draggy");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(&appimage, &link).unwrap();
        let mode = appimage_mode(link.clone(), appimage.clone());

        let Step::LinkRemove { link: planned } = plan(Change::Remove, &mode, "unused") else {
            panic!("expected remove step");
        };
        assert_eq!(planned, link);
        assert_eq!(link_remove(&link), Outcome::Done);
        assert!(fs::symlink_metadata(&link).is_err());

        // Something else at the same path: Remove does nothing from `plan`.
        fs::write(&link, "").unwrap();
        assert_eq!(plan(Change::Remove, &mode, "unused"), Step::Nothing);
    }

    #[test]
    fn appimage_link_lives_under_home_local_bin() {
        use std::ffi::OsStr;
        assert_eq!(
            appimage_link_from_home(Some(OsStr::new("/home/garrett"))),
            Some(PathBuf::from("/home/garrett/.local/bin/draggy"))
        );
        assert_eq!(appimage_link_from_home(None), None);
        assert_eq!(appimage_link_from_home(Some(OsStr::new(""))), None);
    }

    #[test]
    fn appimage_name_check_is_case_insensitive() {
        assert!(is_appimage_name(Path::new("Draggy-3.0.19.AppImage")));
        assert!(is_appimage_name(Path::new("draggy.appimage")));
        assert!(is_appimage_name(Path::new("DRAGGY.AppImage")));
        assert!(!is_appimage_name(Path::new("other.AppImage")));
        assert!(!is_appimage_name(Path::new("draggy")));
        assert!(!is_appimage_name(Path::new("")));
    }

    #[test]
    fn link_parent_on_path_detects_the_folder() {
        use std::ffi::OsStr;
        let path = OsStr::new("/usr/bin:/home/x/.local/bin:/usr/local/bin");
        let mode = appimage_mode(
            PathBuf::from("/home/x/.local/bin/draggy"),
            PathBuf::from("/tmp/x.AppImage"),
        );
        assert!(link_parent_on_path(&mode, Some(path)));
        let other = appimage_mode(
            PathBuf::from("/home/other/bin/draggy"),
            PathBuf::from("/tmp/x.AppImage"),
        );
        assert!(!link_parent_on_path(&other, Some(path)));
        assert!(!link_parent_on_path(&mode, None));
    }

    /// The same scripts without the prompt, so the quoting runs for real on a Mac without asking anyone.
    #[cfg(target_os = "macos")]
    async fn run_unprivileged(script: &str, paths: &[&Path]) -> Outcome {
        let mut all = args(paths);
        all.push("unused prompt".into());
        run(&script.replace(PRIVILEGED, ""), all).await
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn hostile_paths_stay_inside_their_quotes() {
        let dir = tempfile::tempdir().unwrap();
        let hostile = "it's \"$(echo x)\" `echo y` $HOME \\ ; echo z\nnew line '";
        let program = bundle(&dir.path().join(hostile), "Draggy.app");
        let link = dir.path().join(format!("bin {hostile}")).join("draggy");

        assert_eq!(
            run_unprivileged(INSTALL, &[&program, &link]).await,
            Outcome::Done
        );
        assert_eq!(fs::read_link(&link).unwrap(), program);
        assert_eq!(fs::read_dir(link.parent().unwrap()).unwrap().count(), 1);
        let mode = mac_mode(link.clone(), Ok(program.clone()));
        assert_eq!(read(&mode).0, Link::Linked);

        let other = bundle(dir.path(), "Old.app");
        fs::remove_file(&link).unwrap();
        symlink(dir.path().join("Gone.app/Contents/MacOS/draggy"), &link).unwrap();
        assert_eq!(
            run_unprivileged(INSTALL, &[&other, &link]).await,
            Outcome::Done
        );
        assert_eq!(fs::read_link(&link).unwrap(), other);

        assert_eq!(run_unprivileged(REMOVE, &[&link]).await, Outcome::Done);
        assert!(fs::symlink_metadata(&link).is_err());

        fs::write(&link, "mine").unwrap();
        assert!(matches!(
            run_unprivileged(INSTALL, &[&program, &link]).await,
            Outcome::Failed(_)
        ));
        assert!(matches!(
            run_unprivileged(REMOVE, &[&link]).await,
            Outcome::Failed(_)
        ));
        assert_eq!(fs::read_to_string(&link).unwrap(), "mine");
    }
}
