//! What the two copies of a project agreed on, and taking over here what a run changed there. Files come first, then
//! deletions, and those only when nothing about them is in doubt.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use super::SyncHook;
use super::listing::{Kind, Listing, Name, There, folders_above};
use super::local::{
    Recorder, Spot, Stamp, digest, is_folder, is_git, path_in, place, same_bytes, set_mode, spot,
    stamp,
};
use crate::files::SKIPPED_DIRS;

/// A run that removes more files than this, and more than half of the project, is more likely an accident than a wish.
const MANY: usize = 10;
/// Files named one by one in the run's output.
const NAMED: usize = 10;

/// A file both copies hold.
#[derive(Clone, Copy, Debug)]
pub(super) struct Agreed {
    /// None when the file here was never the same, as after an edit here won.
    pub(super) here: Option<Stamp>,
    pub(super) there: There,
    /// The content, when a later write there could leave `there` as it is, so the file is compared once more.
    pub(super) unsure: Option<[u8; 32]>,
}

#[derive(Debug, Default)]
pub(super) struct Copies {
    pub(super) files: BTreeMap<Name, Agreed>,
    pub(super) folders: BTreeSet<Name>,
    /// Files that had no place here, by what they were there, so each is saved aside and named once.
    aside: BTreeMap<Name, There>,
    /// Files kept here because a link took their place there, each named once.
    linked: BTreeSet<Name>,
    /// Files something there left no room for, each named once.
    pub(super) unsent: BTreeSet<Name>,
}

/// Where a project's changes go on this computer.
#[derive(Clone, Debug)]
pub(super) struct Home {
    pub(super) project: PathBuf,
    /// Where this session saves copies that lost to an edit here.
    pub(super) conflicts: PathBuf,
    pub(super) hook: Option<SyncHook>,
}

/// Files that were fetched into a folder of their own.
pub(super) struct Fetched<'a> {
    pub(super) staging: &'a Path,
    /// Whether tar unpacked everything, or only what came before an error.
    pub(super) clean: bool,
    pub(super) listing: &'a Listing,
    /// What `Listing::twins` found.
    pub(super) twins: BTreeMap<Name, Name>,
}

/// What became of the fetched files that were not simply taken over.
#[derive(Debug, Default)]
pub(super) struct Brought {
    /// Kept as edited here, with where the run's copy is.
    pub(super) edited: Vec<(Name, PathBuf)>,
    /// Something else is in their place, with where the run's copy is.
    pub(super) blocked: Vec<(Name, PathBuf)>,
    /// Not written, with why.
    pub(super) failed: Vec<(Name, String)>,
}

enum Took {
    Over,
    Edited(PathBuf),
    Blocked(PathBuf),
}

impl Copies {
    /// The files to fetch: new there, different from what was agreed, or not surely the same.
    pub(super) fn wanted(&self, project: &Path, listing: &Listing) -> Vec<Name> {
        let settled = |name: &Name, there: &There| {
            let agreed = self.files.get(name);
            agreed.is_some_and(|agreed| agreed.unsure.is_none() && agreed.there == *there)
                || (self.aside.get(name) == Some(there) && spot(project, name) == Spot::Taken)
        };
        listing
            .entries
            .iter()
            .filter(|(name, there)| {
                there.kind == Kind::File && !is_git(name) && !settled(name, there)
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// How many files a run could take away, without those a command makes again, such as installed packages.
    pub(super) fn own_files(&self) -> usize {
        self.files.keys().filter(|name| own(name)).count()
    }
}

fn own(name: &[u8]) -> bool {
    let generated = |folder: &[u8]| {
        let part = folder.rsplit(|&byte| byte == b'/').next();
        SKIPPED_DIRS
            .iter()
            .any(|skipped| part == Some(skipped.as_bytes()))
    };
    !folders_above(name).any(generated)
}

/// Up to `NAMED` files and a count for the rest, on one line.
pub(super) fn named(names: &[Name]) -> String {
    let line = |name: &Name| String::from_utf8_lossy(name).replace(['\n', '\r'], " ");
    let mut text: Vec<String> = names.iter().take(NAMED).map(line).collect();
    if names.len() > NAMED {
        text.push(format!("{} more", names.len() - NAMED));
    }
    text.join(", ")
}

/// A line for each file whose other copy was saved aside, up to `NAMED`, then where the rest are.
pub(super) fn asides(what: &str, kept: &[(Name, PathBuf)]) -> Vec<String> {
    let mut lines: Vec<String> = kept
        .iter()
        .take(NAMED)
        .map(|(name, aside)| {
            let name = named(std::slice::from_ref(name));
            format!("[{what} {name}; the host's copy is at {}]", aside.display())
        })
        .collect();
    if let Some((_, aside)) = kept.get(NAMED) {
        let folder = aside.parent().unwrap_or(aside).display();
        let more = kept.len() - NAMED;
        lines.push(format!(
            "[{what} {more} more files; the first of those copies is in {folder}]"
        ));
    }
    lines
}

impl Home {
    /// Takes over the fetched `names`.
    pub(super) fn bring(
        &self,
        copies: &mut Copies,
        fetched: &Fetched<'_>,
        names: &[Name],
        brought: &mut Brought,
    ) {
        for name in names {
            match self.bring_one(copies, fetched, name) {
                Ok(Took::Over) => {}
                Ok(Took::Edited(aside)) => brought.edited.push((name.clone(), aside)),
                Ok(Took::Blocked(aside)) => brought.blocked.push((name.clone(), aside)),
                Err(why) => brought.failed.push((name.clone(), why)),
            }
        }
    }

    fn bring_one(
        &self,
        copies: &mut Copies,
        fetched: &Fetched<'_>,
        name: &Name,
    ) -> Result<Took, String> {
        let (staged, there) = staged(fetched, name)?;
        let target = path_in(&self.project, name).ok_or(NO_SUCH_NAME)?;
        let agreed = copies.files.get(name).copied();
        let content = digest(&staged);
        let unsure = content.filter(|_| fetched.listing.too_fresh(&there));
        let mut agree = |here| {
            let agreed = Agreed {
                here,
                there,
                unsure,
            };
            copies.files.insert(name.clone(), agreed);
        };
        let here = match spot(&self.project, name) {
            Spot::Taken => {
                let aside = self.save_aside(&staged, name)?;
                copies.aside.insert(name.clone(), there);
                return Ok(Took::Blocked(aside));
            }
            Spot::Free => None,
            Spot::File(now) => Some(now),
        };
        let agreed_here = agreed.and_then(|agreed| agreed.here);
        let as_agreed =
            matches!((here, agreed_here), (Some(now), Some(then)) if now.same_content(&then));
        // Only compared once more and still the same there, so whatever happened here since stands.
        let unchanged_there = agreed
            .and_then(|agreed| agreed.unsure)
            .is_some_and(|then| content == Some(then));
        if unchanged_there && !as_agreed {
            agree(agreed_here);
            return Ok(Took::Over);
        }
        let same = here.is_some() && same_bytes(&staged, &target);
        if here.is_some() && !as_agreed {
            if same {
                agree(here);
                return Ok(Took::Over);
            }
            let aside = self.save_aside(&staged, name)?;
            agree(agreed_here);
            return Ok(Took::Edited(aside));
        }
        let mode = agreed
            .filter(|agreed| agreed.there.mode != there.mode)
            .map(|_| there.mode);
        if !same {
            self.write(&staged, &target, mode)?;
        } else if let Some(mode) = mode {
            set_mode(&target, mode).map_err(|error| error.to_string())?;
        }
        agree(stamp(&target));
        Ok(Took::Over)
    }

    /// Writes one of the run's files and tells the hook.
    fn write(&self, staged: &Path, target: &Path, mode: Option<u32>) -> Result<(), String> {
        let recorder = self.recorder();
        let written = recorder.before(target).and_then(|before| {
            let after = recorder.before(staged)?;
            place(staged, target, mode)?;
            recorder.changed(target, before.as_deref(), after.as_deref());
            Ok(())
        });
        written.map_err(|error| error.to_string())
    }

    /// Takes over the files whose place a deletion has cleared since, as when a folder became a file. Returns the rest.
    pub(super) fn place_blocked(
        &self,
        copies: &mut Copies,
        blocked: Vec<(Name, PathBuf)>,
    ) -> Vec<(Name, PathBuf)> {
        let mut left = Vec::new();
        for (name, aside) in blocked {
            let target =
                path_in(&self.project, &name).filter(|_| spot(&self.project, &name) == Spot::Free);
            let placed = target.filter(|target| self.write(&aside, target, None).is_ok());
            match (placed, copies.aside.get(&name).copied()) {
                (Some(target), Some(there)) => {
                    let agreed = Agreed {
                        here: stamp(&target),
                        there,
                        unsure: digest(&aside),
                    };
                    copies.files.insert(name.clone(), agreed);
                    copies.aside.remove(&name);
                    let _ = fs::remove_file(aside);
                }
                _ => left.push((name, aside)),
            }
        }
        left
    }

    /// Saves the host's copy of a file that is about to be overwritten there by the edit made here. None when it holds
    /// nothing of its own.
    pub(super) fn keep_theirs(
        &self,
        copies: &Copies,
        fetched: &Fetched<'_>,
        name: &Name,
    ) -> Result<Option<PathBuf>, String> {
        let (staged, _) = staged(fetched, name)?;
        let agreed = copies.files.get(name).and_then(|agreed| agreed.unsure);
        if (agreed.is_some() && agreed == digest(&staged))
            || path_in(&self.project, name).is_some_and(|target| same_bytes(&staged, &target))
        {
            return Ok(None);
        }
        self.save_aside(&staged, name).map(Some)
    }

    /// Never over an earlier copy of the same file.
    fn save_aside(&self, staged: &Path, name: &[u8]) -> Result<PathBuf, String> {
        for number in 1..1000 {
            let aside =
                path_in(&self.conflicts.join(number.to_string()), name).ok_or(NO_SUCH_NAME)?;
            if fs::symlink_metadata(&aside).is_ok() {
                continue;
            }
            place(staged, &aside, None).map_err(|error| error.to_string())?;
            return Ok(aside);
        }
        Err("too many copies of it are saved already".into())
    }

    fn recorder(&self) -> Recorder<'_> {
        Recorder {
            project: &self.project,
            hook: self.hook.as_ref(),
        }
    }

    /// Makes the folders that are new there, which matters for the empty ones.
    pub(super) fn make_folders(&self, copies: &mut Copies, listing: &Listing) {
        for name in listing.folders() {
            if is_git(&name) || copies.folders.contains(&name) {
                continue;
            }
            if spot(&self.project, &name) == Spot::Free
                && let Some(path) = path_in(&self.project, &name)
            {
                let _ = fs::create_dir_all(path);
            }
            if is_folder(&self.project, &name) {
                copies.folders.insert(name);
            }
        }
    }

    /// Removes here what the run removed there, or says that it stays because of `doubt`. `own_before` counts the
    /// project's own files before the run's came.
    pub(super) fn remove(
        &self,
        copies: &mut Copies,
        listing: &Listing,
        doubt: Option<&str>,
        own_before: usize,
        notes: &mut Vec<String>,
    ) {
        let gone = self.gone(copies, listing, notes);
        if let Some(doubt) = doubt {
            if !gone.is_empty() {
                notes.push(format!(
                    "[{doubt}, so nothing is removed from the project. Missing on the host but kept here for now: {}]",
                    named(&gone)
                ));
            }
            return;
        }
        let lost = self.lost(copies, listing, &gone);
        let nothing_left = !listing
            .entries
            .iter()
            .any(|(name, there)| there.kind != Kind::Folder && own(name));
        if lost > 0 && ((lost > MANY && lost * 2 > own_before) || nothing_left) {
            // Forgotten, so the next command finds them on the host again.
            for name in &gone {
                copies.files.remove(name);
            }
            let there = listing.folders();
            copies.folders.retain(|name| there.contains(name));
            notes.push(format!(
                "[The command removed {lost} of {own_before} project files on the host. Draggy does not take over a deletion that large: they are kept here and are sent to the host again before the next command. To remove them, delete them in the project itself.]"
            ));
            return;
        }
        let renamed = self.by_length(copies, listing, &gone);
        let recorder = self.recorder();
        let mut stuck = Vec::new();
        for name in gone {
            let Some(path) = path_in(&self.project, &name) else {
                continue;
            };
            // On a disk that ignores case, the file under its new spelling is this very file.
            let spelled = renamed
                .get(&length(copies, &name))
                .into_iter()
                .flatten()
                .filter_map(|other| path_in(&self.project, other))
                .find(|other| same_file(&path, other));
            let removed = match &spelled {
                Some(other) => fs::rename(&path, other),
                None => recorder.before(&path).and_then(|before| {
                    fs::remove_file(&path)?;
                    recorder.changed(&path, before.as_deref(), None);
                    Ok(())
                }),
            };
            match removed {
                Ok(()) => {
                    copies.files.remove(&name);
                }
                Err(_) => stuck.push(name),
            }
        }
        if !stuck.is_empty() {
            notes.push(format!(
                "[Removed on the host but could not be removed here: {}]",
                named(&stuck)
            ));
        }
        self.remove_folders(copies, listing);
    }

    /// The agreed files that are missing there and unchanged here. One edited here since stays and is sent again.
    fn gone(&self, copies: &mut Copies, listing: &Listing, notes: &mut Vec<String>) -> Vec<Name> {
        let missing: Vec<(Name, Option<Stamp>)> = copies
            .files
            .iter()
            .filter(|(name, _)| listing.file(name).is_none())
            .map(|(name, agreed)| (name.clone(), agreed.here))
            .collect();
        let (mut linked, mut gone) = (Vec::new(), Vec::new());
        for (name, here) in missing {
            if listing.behind_link(&name) {
                if copies.linked.insert(name.clone()) {
                    linked.push(name);
                }
                continue;
            }
            match spot(&self.project, &name) {
                Spot::Free => {
                    copies.files.remove(&name);
                }
                Spot::File(now) if here.is_some_and(|here| now.same_content(&here)) => {
                    gone.push(name);
                }
                Spot::File(_) | Spot::Taken => {}
            }
        }
        if !linked.is_empty() {
            notes.push(format!(
                "[A link took the place of files on the host, and links are not copied, so these stay as they are here: {}]",
                named(&linked)
            ));
        }
        gone
    }

    /// Only empty ones: whatever else a folder holds here was never the host's to remove.
    fn remove_folders(&self, copies: &mut Copies, listing: &Listing) {
        let there = listing.folders();
        let gone: Vec<Name> = copies
            .folders
            .iter()
            .rev()
            .filter(|name| !there.contains(*name) && !listing.behind_link(name))
            .cloned()
            .collect();
        for name in gone {
            if is_folder(&self.project, &name)
                && let Some(path) = path_in(&self.project, &name)
            {
                let _ = fs::remove_dir(path);
            }
            copies.folders.remove(&name);
        }
    }

    /// The agreed files still there that are as long as one of `gone`, by that length.
    fn by_length(
        &self,
        copies: &Copies,
        listing: &Listing,
        gone: &[Name],
    ) -> HashMap<Option<u64>, Vec<Name>> {
        let lengths: HashSet<Option<u64>> = gone.iter().map(|name| length(copies, name)).collect();
        let mut names: HashMap<Option<u64>, Vec<Name>> = HashMap::new();
        for name in copies.files.keys() {
            let length = length(copies, name);
            if length.is_some() && lengths.contains(&length) && listing.file(name).is_some() {
                names.entry(length).or_default().push(name.clone());
            }
        }
        names
    }

    /// How many of the project's own files in `gone` leave no copy behind. A moved file has one under its new name.
    fn lost(&self, copies: &Copies, listing: &Listing, gone: &[Name]) -> usize {
        let content = |name: &Name| path_in(&self.project, name).and_then(|path| digest(&path));
        let left: HashSet<[u8; 32]> = self
            .by_length(copies, listing, gone)
            .values()
            .flatten()
            .filter_map(content)
            .collect();
        gone.iter()
            .filter(|name| {
                own(name)
                    && length(copies, name) != Some(0)
                    && !content(name).is_some_and(|content| left.contains(&content))
            })
            .count()
    }
}

const NO_SUCH_NAME: &str = "this computer cannot hold a file of that name";
const ONE_PLACE: &str = "another file there has the same name in other upper and lower case, and this computer keeps only one of them";

fn length(copies: &Copies, name: &Name) -> Option<u64> {
    copies.files.get(name)?.here.map(|here| here.len)
}

fn same_file(one: &Path, other: &Path) -> bool {
    matches!((fs::canonicalize(one), fs::canonicalize(other)), (Ok(one), Ok(other)) if one == other)
}

/// The fetched file and what the listing says of it, if it is a file and came whole.
fn staged(fetched: &Fetched<'_>, name: &[u8]) -> Result<(PathBuf, There), String> {
    let there = fetched
        .listing
        .file(name)
        .ok_or("it is not in the listing")?;
    let path = path_in(fetched.staging, name).ok_or(NO_SUCH_NAME)?;
    // On a disk that ignores case both were unpacked into one file, and nobody can tell whose content it holds.
    let twin = fetched.twins.get(name);
    if twin
        .and_then(|twin| path_in(fetched.staging, twin))
        .is_some_and(|twin| same_file(&path, &twin))
    {
        return Err(ONE_PLACE.into());
    }
    match spot(fetched.staging, name) {
        Spot::File(stamp) if fetched.clean || stamp.len == there.len => Ok((path, there)),
        _ => Err("the host did not send it whole".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::listing::parse;
    use super::*;

    #[test]
    fn two_names_in_one_place_are_refused_and_never_mixed_up() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (staging, project) = (dir.path().join("staging"), dir.path().join("project"));
        fs::create_dir_all(&staging).expect("staging");
        fs::create_dir_all(&project).expect("project");
        fs::write(staging.join("Foo.rs"), "one").expect("write");
        fs::write(staging.join("foo.rs"), "two").expect("write");
        let one_place = fs::read_dir(&staging).expect("folder").count() == 1;
        let output = b"//x81a4 0 9 9 ../k.clock\n//x81a4 3 1 1 ./Foo.rs\n//x81a4 3 1 1 ./foo.rs\n//end 0 0\n";
        let listing = parse(output, ".mark").expect("reads");
        let fetched = Fetched {
            staging: &staging,
            clean: true,
            listing: &listing,
            twins: listing.twins(),
        };
        let home = Home {
            project: project.clone(),
            conflicts: dir.path().join("conflicts"),
            hook: None,
        };
        let names = [b"Foo.rs".to_vec(), b"foo.rs".to_vec()];
        let (mut copies, mut brought) = (Copies::default(), Brought::default());
        home.bring(&mut copies, &fetched, &names, &mut brought);
        if one_place {
            assert_eq!(brought.failed.len(), 2);
            assert_eq!(fs::read_dir(&project).expect("folder").count(), 0);
        } else {
            assert!(brought.failed.is_empty());
            let read = |name: &str| fs::read_to_string(project.join(name)).expect("read");
            assert_eq!(
                (read("Foo.rs"), read("foo.rs")),
                ("one".into(), "two".into())
            );
        }
    }
}
