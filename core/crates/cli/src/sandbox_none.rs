//! The command sandbox runs only on Linux for now; elsewhere commands run on this computer, as before.

use std::path::Path;

use draggy_tools::shell::{CommandOutput, CommandRequest, ShellError};
use tokio::runtime::Handle;

use crate::run::Notices;

const ONLY_LINUX: &str = "draggy: the command sandbox runs only on Linux for now.";

/// Never made off Linux.
#[derive(Clone)]
pub enum Vm {}

impl Vm {
    pub async fn run(&self, _: &Path, _: CommandRequest) -> Result<CommandOutput, ShellError> {
        match *self {}
    }
}

/// No VM, and no notice: an empty reason, unless the network was asked for.
pub fn open(_: &Handle, _: &Path, network: bool, _: Notices) -> Result<Vm, String> {
    Err(if network {
        "--network needs the command sandbox, which runs only on Linux for now".to_owned()
    } else {
        String::new()
    })
}

pub fn status() -> u8 {
    eprintln!("{ONLY_LINUX}");
    1
}

pub fn install(_: Option<&Path>) -> u8 {
    status()
}
