//! The macOS "Command line tool" row: a `/usr/local/bin/draggy` link to the `draggy` program inside the running
//! app, made and removed through the system's administrator prompt, as VS Code installs its `code` command.

use std::ffi::OsString;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::Serialize;

/// Where the link goes. `/usr/local/bin` is on the default PATH of every macOS shell.
pub const LINK: &str = "/usr/local/bin/draggy";

/// Arguments: the program, the link, the prompt text. Paths reach the shell only through `quoted form of`.
/// The test before `ln` refuses anything but a link; a file placed between the test and `ln` is still replaced.
const INSTALL: &str = r#"on run argv
	set {cliPath, linkPath, promptText} to argv
	set AppleScript's text item delimiters to "/"
	set linkDir to (text items 1 thru -2 of linkPath) as text
	do shell script "/bin/mkdir -p " & quoted form of linkDir & " && { [ -L " & quoted form of linkPath & " ] || [ ! -e " & quoted form of linkPath & " ]; } && /bin/ln -sfh " & quoted form of cliPath & " " & quoted form of linkPath with prompt promptText with administrator privileges
end run"#;

/// Arguments: the link, the prompt text. Removes the path only while it is a link.
const REMOVE: &str = r#"on run argv
	set {linkPath, promptText} to argv
	do shell script "[ -L " & quoted form of linkPath & " ] && /bin/rm " & quoted form of linkPath with prompt promptText with administrator privileges
end run"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Link {
    Missing,
    /// Leads to this app's program.
    Linked,
    /// Leads to `draggy` in some app bundle other than this one, or to one that is gone.
    Stale,
    /// A file, a folder, or a link to something that is not Draggy's: left alone.
    Taken,
}

/// Why this app cannot be linked to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Blocked {
    /// Gatekeeper runs the app from a random read-only copy that goes away, so a link to it would break.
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Install,
    Remove,
}

/// The one step that runs with administrator rights: a fixed script and its arguments.
#[derive(Debug, PartialEq, Eq)]
pub struct Privileged {
    pub script: &'static str,
    pub args: Vec<OsString>,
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

/// What is at `link` now, measured against `program` when the app has one.
pub fn read(link: &Path, program: Option<&Path>) -> (Link, Option<String>) {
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
    let same = |program: &Path| {
        let ends = (fs::canonicalize(link), fs::canonicalize(program));
        matches!(ends, (Ok(a), Ok(b)) if a == b)
    };
    if program.is_some_and(same) {
        (Link::Linked, None)
    } else if is_bundle_program(&link.parent().unwrap_or(Path::new("/")).join(&target)) {
        (Link::Stale, shown)
    } else {
        (Link::Taken, shown)
    }
}

/// The privileged step for `change`, or None when there is nothing to do or it is refused: an install never
/// replaces what is not Draggy's link, and needs a program that will stay where it is.
pub fn plan(
    change: Change,
    link: &Path,
    program: Option<&Path>,
    prompt: &str,
) -> Option<Privileged> {
    let (state, _) = read(link, program);
    match (change, state, program) {
        (Change::Install, Link::Missing | Link::Stale, Some(program)) => Some(Privileged {
            script: INSTALL,
            args: vec![program.into(), link.into(), prompt.into()],
        }),
        (Change::Remove, Link::Linked | Link::Stale, _) => Some(Privileged {
            script: REMOVE,
            args: vec![link.into(), prompt.into()],
        }),
        _ => None,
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

/// This app's program, from the resolved path of the running executable.
fn this_program() -> Result<PathBuf, Blocked> {
    let exe = std::env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|_| Blocked::NoProgram)?;
    program_in_bundle(&exe)
}

/// The row's state now.
pub fn report() -> Report {
    let program = this_program();
    let (link, target) = read(Path::new(LINK), program.as_deref().ok());
    Report {
        link,
        target,
        blocked: program.err(),
        error: None,
    }
}

/// Installs or removes the link, then reads the state again.
pub async fn apply(change: Change, prompt: &str) -> Report {
    let program = this_program();
    let step = plan(change, Path::new(LINK), program.as_deref().ok(), prompt);
    let error = match step {
        Some(step) => match run(step.script, step.args).await {
            Outcome::Failed(message) => Some(message),
            Outcome::Done | Outcome::Cancelled => None,
        },
        None => None,
    };
    Report { error, ..report() }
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
        assert_eq!(read(&link, Some(&program)), (Link::Missing, None));

        symlink(&program, &link).unwrap();
        assert_eq!(read(&link, Some(&program)), (Link::Linked, None));
        assert_eq!(read(&link, None).0, Link::Stale);

        fs::remove_file(&link).unwrap();
        symlink(&other, &link).unwrap();
        assert_eq!(
            read(&link, Some(&program)),
            (Link::Stale, Some(other.to_string_lossy().into()))
        );

        let gone = dir.path().join("Old/Draggy.app/Contents/MacOS/draggy");
        fs::remove_file(&link).unwrap();
        symlink(&gone, &link).unwrap();
        assert_eq!(read(&link, Some(&program)).0, Link::Stale);

        fs::remove_file(&link).unwrap();
        symlink("/opt/homebrew/bin/draggy", &link).unwrap();
        assert_eq!(
            read(&link, Some(&program)),
            (Link::Taken, Some("/opt/homebrew/bin/draggy".into()))
        );

        fs::remove_file(&link).unwrap();
        fs::write(&link, "#!/bin/sh\n").unwrap();
        assert_eq!(read(&link, Some(&program)), (Link::Taken, None));
    }

    #[test]
    fn install_never_replaces_what_is_not_draggys_link() {
        let dir = tempfile::tempdir().unwrap();
        let program = bundle(dir.path(), "Draggy.app");
        let link = dir.path().join("draggy");

        let step = plan(Change::Install, &link, Some(&program), "why").unwrap();
        assert_eq!(step.script, INSTALL);
        assert_eq!(step.args, args(&[&program, &link, Path::new("why")]));
        assert_eq!(plan(Change::Remove, &link, Some(&program), "why"), None);
        assert_eq!(plan(Change::Install, &link, None, "why"), None);

        fs::write(&link, "").unwrap();
        assert_eq!(plan(Change::Install, &link, Some(&program), "why"), None);
        assert_eq!(plan(Change::Remove, &link, Some(&program), "why"), None);
        fs::remove_file(&link).unwrap();
        symlink("/usr/bin/true", &link).unwrap();
        assert_eq!(plan(Change::Install, &link, Some(&program), "why"), None);
        assert_eq!(plan(Change::Remove, &link, Some(&program), "why"), None);
    }

    #[test]
    fn remove_takes_only_a_link_to_a_draggy_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let program = bundle(dir.path(), "Draggy.app");
        let link = dir.path().join("draggy");
        symlink(&program, &link).unwrap();
        assert_eq!(plan(Change::Install, &link, Some(&program), "why"), None);
        let step = plan(Change::Remove, &link, Some(&program), "why").unwrap();
        assert_eq!(step.script, REMOVE);
        assert_eq!(step.args, args(&[&link, Path::new("why")]));

        fs::remove_file(&link).unwrap();
        symlink(dir.path().join("Gone.app/Contents/MacOS/draggy"), &link).unwrap();
        assert!(plan(Change::Install, &link, Some(&program), "why").is_some());
        assert!(plan(Change::Remove, &link, None, "why").is_some());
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
        assert_eq!(read(&link, Some(&program)).0, Link::Linked);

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
