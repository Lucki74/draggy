//! Follows a path that a file or a link in a project names, step by step, so that nothing on another computer or on a
//! device is ever asked. On Windows asking is enough to make this computer sign in there.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};

use draggy_js::paths::elsewhere;

use crate::fs_guard::lexical;

/// As many as Linux follows.
const MAX_LINKS: usize = 40;

/// Where `named` leads from the folder `root`, without a link in it. A share is left alone unless `root` lies on it.
/// `is_refused` tells that case from a path that leads nowhere.
pub fn resolve(root: &Path, named: &Path) -> io::Result<PathBuf> {
    let joined = root.join(named);
    if !joined.is_absolute() || !is_near(root, named) || !is_near(root, &joined) {
        return Err(refused());
    }
    // Windows takes ".." out of a path before it looks at the disk, other systems on the way.
    let start = if cfg!(windows) {
        lexical(&joined)
    } else {
        joined
    };
    // The way to `root` is the app's own.
    let (mut at, rest) = match start.strip_prefix(root) {
        Ok(rest) => (root.to_path_buf(), rest),
        Err(_) => (PathBuf::new(), start.as_path()),
    };
    let mut steps = steps(rest);
    let mut links = 0;
    while let Some(step) = steps.pop_front() {
        if step == ".." {
            if !cfg!(windows) {
                at = at.canonicalize()?;
            }
            at.pop();
            continue;
        }
        let next = at.join(step);
        // A drive or the root folder is no link, and a drive's letter alone is no folder.
        if next.parent().is_none() || !fs::symlink_metadata(&next)?.is_symlink() {
            at = next;
            continue;
        }
        links += 1;
        if links > MAX_LINKS {
            return Err(io::Error::other("leads through too many links"));
        }
        let target = fs::read_link(&next)?;
        if !is_near(root, &target) {
            return Err(refused());
        }
        for step in self::steps(&target).into_iter().rev() {
            steps.push_front(step);
        }
    }
    Ok(at)
}

/// Whether an error of `resolve` or `plain_file::read` came from a rule here and not from the disk.
pub fn is_refused(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::CrossesDevices | ErrorKind::FileTooLarge
    )
}

fn refused() -> io::Error {
    let why = "leads to another computer or to a device";
    io::Error::new(ErrorKind::CrossesDevices, why)
}

/// Decided by the text alone, before the disk is asked.
fn is_near(root: &Path, path: &Path) -> bool {
    let place = |path: &Path| elsewhere(&path.to_string_lossy());
    let Some(there) = place(path) else {
        return true;
    };
    let real = || root.canonicalize().ok().and_then(|root| place(&root));
    place(root).as_ref() == Some(&there) || real() == Some(there)
}

fn steps(path: &Path) -> VecDeque<OsString> {
    path.components()
        .filter(|part| *part != Component::CurDir)
        .map(|part| part.as_os_str().to_owned())
        .collect()
}

/// Tests: a link at `link` to the folder `target`, of the kind that every account may make.
#[cfg(all(test, unix))]
pub(crate) fn link_folder(link: &Path, target: &Path) {
    std::os::unix::fs::symlink(target, link).expect("a link");
}

#[cfg(all(test, windows))]
pub(crate) use crate::spawn::make_junction as link_folder;

#[cfg(test)]
mod tests {
    use super::*;

    fn refuses(root: &Path, named: &str) -> bool {
        resolve(root, Path::new(named)).is_err_and(|error| is_refused(&error))
    }

    #[test]
    fn a_path_leads_where_the_system_says() {
        let dir = tempfile::tempdir().expect("a folder");
        let dir = fs::canonicalize(dir.path()).expect("the folder");
        // git writes and takes paths without Windows' long form.
        let dir = crate::vm::git_guard::plain(dir);
        for name in ["a/b", "c/d"] {
            fs::create_dir_all(dir.join(name)).expect("a folder");
        }
        fs::write(dir.join("c/file"), "x").expect("a file");
        link_folder(&dir.join("a/link"), &dir.join("c/d"));
        link_folder(&dir.join("a/twice"), &dir.join("a/link"));
        let root = dir.join("a");
        let long = dir.join("a/link").to_string_lossy().into_owned();
        for (named, leads) in [
            ("b", "a/b"),
            ("./b/.", "a/b"),
            ("../c/file", "c/file"),
            ("link", "c/d"),
            ("twice", "c/d"),
            (long.as_str(), "c/d"),
        ] {
            let found = resolve(&root, Path::new(named)).expect(named);
            assert_eq!(found, dir.join(leads), "{named}");
            let system = root.join(named).canonicalize().expect(named);
            assert_eq!(crate::vm::git_guard::plain(system), found, "{named}");
        }
        for named in ["none", "b/none", "c/file/none"] {
            let error = resolve(&root, Path::new(named)).expect_err(named);
            assert!(!is_refused(&error), "{named}: {error}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_step_up_from_a_link_leaves_where_it_leads() {
        let dir = tempfile::tempdir().expect("a folder");
        let dir = fs::canonicalize(dir.path()).expect("the folder");
        fs::create_dir_all(dir.join("c/d")).expect("a folder");
        fs::write(dir.join("c/file"), "x").expect("a file");
        link_folder(&dir.join("link"), Path::new("c/d"));
        let up = resolve(&dir, Path::new("link/../file"));
        assert_eq!(up.expect("leads somewhere"), dir.join("c/file"));
        let from = resolve(&dir.join("link"), Path::new("../file"));
        assert_eq!(from.expect("leads somewhere"), dir.join("c/file"));

        link_folder(&dir.join("round"), Path::new("round"));
        let error = resolve(&dir, Path::new("round")).expect_err("no end");
        assert!(!is_refused(&error));
    }

    #[test]
    fn another_computer_is_told_by_its_name() {
        let root = std::env::temp_dir();
        for named in ["//host.invalid/share/x", "//?/UNC/host.invalid/share/x"] {
            assert!(refuses(&root, named), "{named}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_another_computer_is_not_followed() {
        let dir = tempfile::tempdir().expect("a folder");
        link_folder(&dir.path().join("a"), Path::new("//host.invalid/share"));
        link_folder(&dir.path().join("b"), Path::new("a"));
        for named in ["a", "a/x", "b/x"] {
            assert!(refuses(dir.path(), named), "{named}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_share_or_device_is_told_by_its_name() {
        for named in [
            r"\\host.invalid\share\x",
            r"\/host.invalid/share/x",
            r"\\?\UNC\host.invalid\share\x",
            r"\\.\pipe\x",
            r"\??\UNC\host.invalid\share\x",
            "C:x",
        ] {
            for root in [r"C:\project", r"\\?\C:\project"] {
                assert!(refuses(Path::new(root), named), "{root} {named}");
            }
        }
        // A project on a share may name its own share and no other.
        let root = Path::new(r"\\nas.invalid\work\project");
        assert!(is_near(root, Path::new("//nas.invalid/work/main/.git")));
        assert!(!is_near(root, Path::new("//nas.invalid/other/main")));
    }
}
