//! The command sandbox runs only on Linux, macOS and Windows; elsewhere commands run on this computer, as before.

use std::path::Path;

use draggy_tools::shell::{CommandOutput, CommandRequest, ShellError};
use tokio::runtime::Handle;

use crate::session::Notices;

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

impl draggy_agent_tools::CommandRunner for Vm {
    fn run(&self, _: &Path, _: CommandRequest) -> draggy_agent_tools::commands::RunFuture<'_> {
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
