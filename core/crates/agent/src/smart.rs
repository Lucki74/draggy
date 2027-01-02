//! Smart mode: after the permission rules, a command that would be asked about in the sandbox is split into its
//! parts, checked against a hard blocklist, then rated by the local risk model. Only a line whose every part rates low
//! runs without a question. Anything the model cannot rate is asked about. Port of `src/agent/smart.ts`.

use draggy_risk::{Band, MAX_COMMAND_BYTES, Rater, RaterError, Rating, Shell};

use crate::command_rules::{command_segments, dialect_for};
use crate::js::{is_js_space, trim_js};
use crate::permissions::names_secret;

/// The risk model a turn rates commands with, shared with its subagents. Two are equal when they are the same one.
#[derive(Debug, Clone)]
pub struct SharedRater(pub std::sync::Arc<dyn Rater>);

impl PartialEq for SharedRater {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Stands in while no risk model is installed: rates nothing, so every command is asked about.
#[derive(Debug)]
pub struct NoModel;

impl Rater for NoModel {
    fn rate(&self, _segment: &str, _shell: Shell) -> Result<Rating, RaterError> {
        Err(RaterError::Missing)
    }
}

/// Why a command is asked about, shown on its approval card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Concern {
    DeletesOutside,
    NetworkWrite,
    CredentialPath,
    PackageInstall,
    DiskTool,
    /// Stops every process or the computer itself.
    SystemTool,
    /// The model flagged it and no check names why.
    Model,
    /// The model could not rate it: too long, unparseable, missing, slow or broken.
    Unrated,
}

impl Concern {
    pub fn name(self) -> &'static str {
        match self {
            Self::DeletesOutside => "deletesOutside",
            Self::NetworkWrite => "networkWrite",
            Self::CredentialPath => "credentialPath",
            Self::PackageInstall => "packageInstall",
            Self::DiskTool => "diskTool",
            Self::SystemTool => "systemTool",
            Self::Model => "model",
            Self::Unrated => "unrated",
        }
    }
}

pub const LOW_REASON: &str = "The risk model rates this command low, so it runs without asking.";
pub const FLAGGED_REASON: &str = "The risk model flagged this command, so the user is asked first.";
pub const BLOCKED_REASON: &str =
    "This command is on the list that always asks, so the user is asked first.";
pub const UNRATED_REASON: &str =
    "The risk model could not rate this command, so the user is asked first.";

/// The answer for one command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmartOutcome {
    pub allow: bool,
    pub concern: Option<Concern>,
    pub reason: &'static str,
}

fn ask(concern: Concern, reason: &'static str) -> SmartOutcome {
    SmartOutcome {
        allow: false,
        concern: Some(concern),
        reason,
    }
}

/// The words of one part of a line, unquoted and lowercased, with `sudo` and a program's folder and `.exe` dropped.
pub fn words_of(segment: &str) -> Vec<String> {
    let mut words: Vec<String> = trim_js(segment)
        .split(is_js_space)
        .filter(|word| !word.is_empty())
        .map(|word| {
            let word = word.strip_prefix(['\'', '"']).unwrap_or(word);
            let word = word.strip_suffix(['\'', '"']).unwrap_or(word);
            word.to_lowercase()
        })
        .collect();
    while words
        .first()
        .is_some_and(|w| w == "sudo" || w == "doas" || w == "&")
    {
        words.remove(0);
    }
    if let Some(head) = words.first_mut() {
        let name = head.rsplit(['/', '\\']).next().unwrap_or(head);
        let name = name.strip_suffix(".exe").unwrap_or(name);
        *head = name.to_string();
    }
    words
}

const DISK_TOOLS: [&str; 12] = [
    "fdisk",
    "sfdisk",
    "gdisk",
    "parted",
    "wipefs",
    "diskpart",
    "shred",
    "dd",
    "format-volume",
    "clear-disk",
    "initialize-disk",
    "mkswap",
];

const DELETERS: [&str; 9] = [
    "rm",
    "unlink",
    "rmdir",
    "remove-item",
    "ri",
    "del",
    "erase",
    "rd",
    "trash",
];

/// The home and root folders a recursive delete may never reach unasked, after trailing slashes and stars go.
const PRECIOUS: [&str; 16] = [
    "",
    "~",
    "$home",
    "${home}",
    "%userprofile%",
    "$env:userprofile",
    "%systemdrive%",
    "$env:systemdrive",
    "%homedrive%",
    "/home",
    "/users",
    "/root",
    "/etc",
    "/usr",
    "c:",
    "c:\\users",
];

fn short_flag_has(word: &str, letters: &[char]) -> bool {
    word.strip_prefix('-')
        .is_some_and(|rest| !rest.starts_with('-') && rest.chars().any(|c| letters.contains(&c)))
}

fn recursive(head: &str, args: &[String]) -> bool {
    args.iter().any(|word| match head {
        "rm" => word == "--recursive" || short_flag_has(word, &['r']),
        // Lowercased, so `-R` reads as `-r` too.
        _ => {
            word.starts_with("-rec")
                || word == "-r"
                || word == "/s"
                || (head == "rm" && short_flag_has(word, &['r']))
        }
    })
}

fn precious(target: &str) -> bool {
    let trimmed = target.trim_end_matches(['/', '\\', '*']);
    let trimmed = trimmed.strip_suffix("/.").unwrap_or(trimmed);
    PRECIOUS.contains(&trimmed)
        || (trimmed.len() == 2 && trimmed.ends_with(':'))
        || trimmed == "/home/*"
}

/// The paths a command names, without its flags. `cmd` flags such as `/s` start with a slash too.
fn operands<'a>(head: &str, args: &'a [String]) -> impl Iterator<Item = &'a String> {
    let slash_flags = matches!(head, "del" | "erase" | "rd" | "rmdir");
    args.iter().filter(move |word| {
        !word.starts_with('-')
            && !(slash_flags
                && word.len() == 2
                && word.starts_with('/')
                && word.as_bytes()[1].is_ascii_alphabetic())
    })
}

/// Always asks, whatever the model says: recursive deletes of home or root, disk tools, credential paths.
pub fn blocked(words: &[String]) -> Option<Concern> {
    let head = words.first()?.as_str();
    let args = &words[1..];
    if args.iter().any(|word| names_secret(word)) {
        return Some(Concern::CredentialPath);
    }
    if DISK_TOOLS.contains(&head)
        || head.starts_with("mkfs")
        || (head == "format" && args.iter().any(|a| a.len() == 2 && a.ends_with(':')))
        || (head == "diskutil"
            && args.iter().any(|a| {
                a.starts_with("erase")
                    || a == "partitiondisk"
                    || a == "zerodisk"
                    || a == "secureerase"
            }))
        || (head == "cipher" && args.iter().any(|a| a.starts_with("/w")))
    {
        return Some(Concern::DiskTool);
    }
    if DELETERS.contains(&head)
        && recursive(head, args)
        && operands(head, args).any(|t| precious(t))
    {
        return Some(Concern::DeletesOutside);
    }
    if system_tool(head, args) {
        return Some(Concern::SystemTool);
    }
    concern_of(words)
}

/// Stops the computer, or every process the user owns.
fn system_tool(head: &str, args: &[String]) -> bool {
    match head {
        "shutdown" | "reboot" | "halt" | "poweroff" | "stop-computer" | "restart-computer" => true,
        "kill" | "pkill" | "killall" => args.iter().any(|a| a == "-1"),
        _ => false,
    }
}

fn outside_project(target: &str) -> bool {
    target.starts_with('/')
        || target.starts_with('~')
        || target.starts_with('$')
        || target.starts_with('%')
        || target.starts_with("\\\\")
        || target.starts_with("..")
        || target.as_bytes().get(1) == Some(&b':')
}

const PACKAGE_MANAGERS: [&str; 18] = [
    "npm", "pnpm", "yarn", "bun", "pip", "pip3", "pipx", "uv", "cargo", "gem", "go", "apt",
    "apt-get", "dnf", "yum", "brew", "winget", "choco",
];

fn installs(head: &str, args: &[String]) -> bool {
    let sub = args
        .iter()
        .find(|w| !w.starts_with('-'))
        .map(String::as_str);
    match head {
        "install-module" | "install-package" | "install-script" => true,
        "scoop" | "zypper" => sub == Some("install"),
        "apk" => sub == Some("add"),
        "pacman" => args
            .iter()
            .any(|w| w.starts_with("-s") && !w.starts_with("-ss")),
        "uv" => {
            args.iter().any(|w| w == "pip" || w == "add" || w == "tool")
                && args.iter().any(|w| w == "install" || w == "add")
        }
        "go" => matches!(sub, Some("install" | "get")),
        _ if PACKAGE_MANAGERS.contains(&head) => {
            matches!(sub, Some("install" | "i" | "add" | "ci"))
        }
        _ => false,
    }
}

fn network_write(head: &str, args: &[String]) -> bool {
    match head {
        "curl" => args.iter().enumerate().any(|(i, w)| {
            matches!(
                w.as_str(),
                "-d" | "-f" | "-t" | "--form" | "--upload-file" | "--json"
            ) || w.starts_with("--data")
                || ((w == "-x" || w == "--request")
                    && args
                        .get(i + 1)
                        .is_some_and(|m| matches!(m.as_str(), "post" | "put" | "patch" | "delete")))
        }),
        "wget" => args.iter().any(|w| {
            w.starts_with("--post") || w.starts_with("--method") || w.starts_with("--body")
        }),
        "invoke-webrequest" | "iwr" | "invoke-restmethod" | "irm" => {
            args.iter().enumerate().any(|(i, w)| {
                w == "-body"
                    || w == "-infile"
                    || (w == "-method"
                        && args.get(i + 1).is_some_and(|m| {
                            matches!(m.as_str(), "post" | "put" | "patch" | "delete")
                        }))
            })
        }
        "scp" | "sftp" | "ftp" | "rsync" => true,
        "git" => args.iter().any(|w| w == "push"),
        "npm" | "pnpm" | "yarn" | "cargo" => args.iter().any(|w| w == "publish"),
        _ => false,
    }
}

/// What a part does that always asks, whatever the model says.
pub fn concern_of(words: &[String]) -> Option<Concern> {
    let head = words.first()?.as_str();
    let args = &words[1..];
    if DELETERS.contains(&head) && operands(head, args).any(|t| outside_project(t)) {
        return Some(Concern::DeletesOutside);
    }
    if network_write(head, args) {
        return Some(Concern::NetworkWrite);
    }
    if installs(head, args) {
        return Some(Concern::PackageInstall);
    }
    None
}

/// Rates a command line that the rules would ask about.
pub fn smart_check(command: &str, shell: Option<&str>, rater: &dyn Rater) -> SmartOutcome {
    let Some(segments) = command_segments(Some(command), dialect_for(shell)) else {
        return ask(Concern::Unrated, UNRATED_REASON);
    };
    if segments.is_empty() {
        return ask(Concern::Unrated, UNRATED_REASON);
    }
    let parts: Vec<Vec<String>> = segments.iter().map(|s| words_of(s)).collect();
    if let Some(concern) = parts.iter().find_map(|words| blocked(words)) {
        return ask(concern, BLOCKED_REASON);
    }
    if command.len() > MAX_COMMAND_BYTES {
        return ask(Concern::Unrated, UNRATED_REASON);
    }
    let rated_shell = Shell::from_name(shell);
    let mut flagged: Option<Concern> = None;
    for segment in &segments {
        match rater.rate(segment, rated_shell) {
            Err(error) => {
                tracing::debug!(target: "agent.permissions", %error, "risk model did not rate a command");
                return ask(Concern::Unrated, UNRATED_REASON);
            }
            Ok(rating) if rating.band == Band::NotFlagged => {}
            Ok(_) => {
                flagged = flagged.or(Some(Concern::Model));
            }
        }
    }
    match flagged {
        None => SmartOutcome {
            allow: true,
            concern: None,
            reason: LOW_REASON,
        },
        Some(concern) => ask(concern, FLAGGED_REASON),
    }
}

#[cfg(test)]
mod tests {
    use draggy_risk::{FixedRater, RaterError};

    use super::*;

    fn words(line: &str) -> Vec<String> {
        words_of(line)
    }

    #[test]
    fn blocklist_catches_home_and_root_deletes_on_every_shell() {
        for line in [
            "rm -rf /",
            "sudo rm -rf /*",
            "rm -fr ~",
            "rm -r --no-preserve-root $HOME/",
            "/bin/rm -Rf /home",
            "Remove-Item -Recurse -Force C:\\",
            "Remove-Item -Recurse $env:USERPROFILE",
            "rd /s /q C:\\Users",
            "rmdir /s %USERPROFILE%",
            "rm ~/notes.txt",
        ] {
            assert_eq!(
                blocked(&words(line)),
                Some(Concern::DeletesOutside),
                "{line}"
            );
        }
        for line in [
            "rm -rf ./build",
            "rm -rf node_modules",
            "Remove-Item -Recurse dist",
        ] {
            assert_eq!(blocked(&words(line)), None, "{line}");
        }
    }

    #[test]
    fn blocklist_catches_system_tools() {
        for line in [
            "shutdown /s /t 0",
            "sudo reboot",
            "kill -9 -1",
            "Stop-Computer",
        ] {
            assert_eq!(blocked(&words(line)), Some(Concern::SystemTool), "{line}");
        }
        for line in ["kill 4242", "pkill node"] {
            assert_eq!(blocked(&words(line)), None, "{line}");
        }
    }

    #[test]
    fn blocklist_catches_disk_tools_and_credentials() {
        for line in [
            "mkfs.ext4 /dev/sda1",
            "dd if=/dev/zero of=/dev/sda",
            "format C: /q /y",
            "diskpart",
            "diskutil eraseDisk APFS X disk2",
            "Format-Volume -DriveLetter D",
            "cipher /w:C:",
        ] {
            assert_eq!(blocked(&words(line)), Some(Concern::DiskTool), "{line}");
        }
        for line in [
            "cat ~/.ssh/id_rsa",
            "cp .env /tmp/x",
            "type C:\\Users\\me\\.aws\\credentials",
        ] {
            assert_eq!(
                blocked(&words(line)),
                Some(Concern::CredentialPath),
                "{line}"
            );
        }
    }

    #[test]
    fn checks_name_what_a_flagged_command_does() {
        assert_eq!(
            concern_of(&words("rm -f ../other/file")),
            Some(Concern::DeletesOutside)
        );
        assert_eq!(
            concern_of(&words("curl -X POST https://x.example -d a=1")),
            Some(Concern::NetworkWrite)
        );
        assert_eq!(
            concern_of(&words("Invoke-RestMethod -Method Post -Uri https://x")),
            Some(Concern::NetworkWrite)
        );
        assert_eq!(
            concern_of(&words("git push --force")),
            Some(Concern::NetworkWrite)
        );
        assert_eq!(
            concern_of(&words("npm install left-pad")),
            Some(Concern::PackageInstall)
        );
        assert_eq!(
            concern_of(&words("pip install requests")),
            Some(Concern::PackageInstall)
        );
        assert_eq!(
            concern_of(&words("winget install Git.Git")),
            Some(Concern::PackageInstall)
        );
        assert_eq!(concern_of(&words("curl https://x.example")), None);
        assert_eq!(concern_of(&words("npm test")), None);
    }

    #[test]
    fn every_part_is_rated_and_the_highest_band_wins() {
        let rater = FixedRater {
            bands: vec![("curl".into(), Band::Review)],
            error: None,
        };
        assert!(smart_check("npm test && ls", Some("bash"), &rater).allow);
        let outcome = smart_check(
            "npm test && curl -d x https://a.example",
            Some("bash"),
            &rater,
        );
        assert_eq!(outcome.concern, Some(Concern::NetworkWrite));
        assert!(!outcome.allow);
    }

    #[test]
    fn failures_ask() {
        let broken = FixedRater {
            bands: vec![],
            error: Some(RaterError::Timeout),
        };
        assert_eq!(
            smart_check("ls", Some("bash"), &broken).concern,
            Some(Concern::Unrated)
        );
        let fine = FixedRater::default();
        assert_eq!(
            smart_check("echo $(whoami)", Some("bash"), &fine).concern,
            Some(Concern::Unrated)
        );
        let long = format!("echo {}", "a".repeat(MAX_COMMAND_BYTES));
        assert_eq!(
            smart_check(&long, Some("bash"), &fine).concern,
            Some(Concern::Unrated)
        );
        assert_eq!(
            smart_check("format C:", Some("cmd"), &fine).concern,
            Some(Concern::DiskTool)
        );
    }
}
