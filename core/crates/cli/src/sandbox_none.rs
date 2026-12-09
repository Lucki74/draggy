//! The command sandbox runs only on Linux, macOS and Windows; elsewhere commands run on this computer, as before.

use std::path::Path;

use draggy_tools::shell::{CommandOutput, CommandRequest, ShellError};
use draggy_tools::vm::setup::SandboxTier;
use tokio::runtime::Handle;

use crate::run::Notices;

const UNSUPPORTED: &str = "draggy: the command sandbox runs only on Linux, macOS and Windows.";

/// Never made on this system.
#[derive(Clone)]
pub enum Vm {}

impl Vm {
    pub fn tools(&self) -> &[String] {
        match *self {}
    }

    pub async fn run(&self, _: &Path, _: CommandRequest) -> Result<CommandOutput, ShellError> {
        match *self {}
    }
}

/// No VM, and no notice: an empty reason, unless the network was asked for.
pub fn open(_: &Handle, _: &Path, network: bool, _: Notices) -> Result<Vm, String> {
    Err(if network {
        "--network needs the command sandbox, which runs only on Linux, macOS and Windows"
            .to_owned()
    } else {
        String::new()
    })
}

pub fn status() -> u8 {
    eprintln!("{UNSUPPORTED}");
    1
}

pub fn install(_: Option<&Path>, _: Option<SandboxTier>) -> u8 {
    status()
}

pub fn tier(_: Option<SandboxTier>) -> u8 {
    status()
}
