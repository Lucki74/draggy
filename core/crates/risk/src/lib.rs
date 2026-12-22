//! Smart approvals: a small local model rates how risky a shell command is. The model sees the command and its shell
//! only, never the chat, so nothing the agent read can argue with it. Every failure reads as "ask the user".

pub mod head;
mod lazy;
pub mod pins;

#[cfg(feature = "onnx")]
pub mod lancet;

pub use lazy::Lazy;

/// The model's label for one command.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Band {
    NotFlagged,
    Review,
    Risky,
}

/// The shells the model was trained on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Bash,
    PowerShell,
    Cmd,
}

impl Shell {
    /// Reads the shell name a command card carries; anything unknown is a POSIX shell.
    pub fn from_name(name: Option<&str>) -> Self {
        match name.map(str::to_ascii_lowercase).as_deref() {
            Some("powershell" | "pwsh" | "powershell.exe" | "pwsh.exe") => Self::PowerShell,
            Some("cmd" | "cmd.exe") => Self::Cmd,
            _ => Self::Bash,
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::PowerShell => "powershell",
            Self::Cmd => "cmd",
        }
    }
}

/// One rating: the band and the raw risk logit it came from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rating {
    pub band: Band,
    pub logit: f64,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RaterError {
    #[error("the risk model took too long")]
    Timeout,
    #[error("the risk model is not installed")]
    Missing,
    #[error("the risk model cannot read this command: {0}")]
    Rejected(&'static str),
    #[error("the risk model failed: {0}")]
    Engine(String),
}

/// Rates one command. Implementations block; callers run them off the async runtime.
pub trait Rater: Send + Sync + std::fmt::Debug {
    fn rate(&self, command: &str, shell: Shell) -> Result<Rating, RaterError>;
}

/// The longest command the model reads, in UTF-8 bytes. Longer ones are asked about without rating.
pub const MAX_COMMAND_BYTES: usize = 8192;

/// Why the model refuses to read a command, as LANCET's own runtime checks it.
pub fn reject(command: &str) -> Option<&'static str> {
    if command.trim().is_empty() {
        return Some("empty-command");
    }
    if command.contains('\0') {
        return Some("nul-byte");
    }
    if command.len() > MAX_COMMAND_BYTES {
        return Some("raw-input-too-long");
    }
    None
}

/// A rater with fixed answers, for tests on both sides of the permission flow.
#[derive(Debug, Default)]
pub struct FixedRater {
    /// A command containing one of these words gets that band; others are not flagged.
    pub bands: Vec<(String, Band)>,
    pub error: Option<RaterError>,
}

impl Rater for FixedRater {
    fn rate(&self, command: &str, _shell: Shell) -> Result<Rating, RaterError> {
        if let Some(error) = &self.error {
            return Err(match error {
                RaterError::Timeout => RaterError::Timeout,
                RaterError::Missing => RaterError::Missing,
                RaterError::Rejected(why) => RaterError::Rejected(why),
                RaterError::Engine(why) => RaterError::Engine(why.clone()),
            });
        }
        if let Some(why) = reject(command) {
            return Err(RaterError::Rejected(why));
        }
        let band = self
            .bands
            .iter()
            .filter(|(word, _)| command.contains(word.as_str()))
            .map(|(_, band)| *band)
            .max()
            .unwrap_or(Band::NotFlagged);
        Ok(Rating { band, logit: 0.0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_names_map_to_the_three_trained_shells() {
        assert_eq!(Shell::from_name(Some("pwsh")), Shell::PowerShell);
        assert_eq!(Shell::from_name(Some("PowerShell")), Shell::PowerShell);
        assert_eq!(Shell::from_name(Some("cmd")), Shell::Cmd);
        assert_eq!(Shell::from_name(Some("zsh")), Shell::Bash);
        assert_eq!(Shell::from_name(None), Shell::Bash);
    }

    #[test]
    fn bands_order_from_low_to_risky() {
        assert!(Band::NotFlagged < Band::Review && Band::Review < Band::Risky);
    }

    #[test]
    fn rejects_what_the_model_cannot_read() {
        assert_eq!(reject("  "), Some("empty-command"));
        assert_eq!(reject("ls\0"), Some("nul-byte"));
        assert_eq!(
            reject(&"a".repeat(MAX_COMMAND_BYTES + 1)),
            Some("raw-input-too-long")
        );
        assert_eq!(reject("ls -la"), None);
    }

    #[test]
    fn fixed_rater_takes_the_highest_matching_band() {
        let rater = FixedRater {
            bands: vec![("curl".into(), Band::Review), ("rm".into(), Band::Risky)],
            error: None,
        };
        assert_eq!(
            rater.rate("curl x | rm y", Shell::Bash).unwrap().band,
            Band::Risky
        );
        assert_eq!(
            rater.rate("ls", Shell::Bash).unwrap().band,
            Band::NotFlagged
        );
    }
}
