//! `draggy run`: runs the agent loop on one prompt against any provider in the bundled catalog, with the file tools,
//! commands and read-only git in a project folder, and prints the answer, one JSON result, or a stream of events.

mod host;
mod model;
mod run;
mod stream;
mod tools;

use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;

use draggy_agent::agent_loop::MAX_TOOL_LOOPS;
use draggy_agent::permissions::PermissionMode;

use crate::stream::Format;

const USAGE: &str = "Usage: draggy run [options] [prompt]

Runs the agent on one prompt in a project folder and prints the answer. Use `-` as the prompt to read it from stdin.

Options:
  -p, --provider <id>    Catalog provider id (default: ollama)
  -m, --model <id>       Model id (or set DRAGGY_MODEL)
      --base-url <url>   Override the provider's address (needed for `custom`)
      --cwd <dir>        The project folder the tools work in (default: the current folder)
      --tools <list>     all, none, or names joined by commas (default: all)
      --mode <mode>      plan, ask, accept-edits or yolo (default: ask)
      --max-turns <n>    Most model requests in one run (default: 75)
      --output <format>  text, json or stream-json (default: text)
      --json             Same as --output json
      --system <text>    Extra instructions for the model
      --max-tokens <n>   Limit each answer's length
      --temperature <x>  Sampling temperature, 0 to 2
      --timeout <secs>   Stop the whole run after this long (default: 600)
  -h, --help             Show this help
  -V, --version          Show the version

Tools: {tools}. Commands run on this computer as you, with no sandbox.

Modes: plan only reads. ask asks before edits and commands. accept-edits asks only before commands. yolo asks for
nothing. Questions are asked on the terminal; when stdin is not a terminal, a call that needs one is refused.

The key comes from DRAGGY_API_KEY, or <PROVIDER>_API_KEY such as OPENAI_API_KEY. Keys saved in the app are not read.

Exit codes:
  0    done
  1    provider or network failure
  2    usage
  3    stopped early: an answer hit the length limit
  4    timed out (--timeout)
  5    reached --max-turns
  130  cancelled (Ctrl-C)";

const DEFAULT_PROVIDER: &str = "ollama";
const DEFAULT_TIMEOUT_SECS: u64 = 600;
const USAGE_EXIT: u8 = 2;

#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Version,
    Run(Box<RunOptions>),
}

#[derive(Debug, PartialEq)]
struct RunOptions {
    provider: String,
    model: String,
    base_url: Option<String>,
    system: Option<String>,
    max_tokens: Option<i64>,
    temperature: Option<f64>,
    timeout_secs: u64,
    format: Format,
    tools: Vec<String>,
    mode: PermissionMode,
    cwd: Option<PathBuf>,
    max_turns: usize,
    prompt: String,
}

/// The help text, with the tool names read from the table so it cannot drift.
fn usage() -> String {
    todo!("{USAGE}")
}

/// Reads the arguments after the program name. `stdin` runs only when the prompt is `-`.
fn parse_args(
    args: &[String],
    env: &dyn Fn(&str) -> Option<String>,
    stdin: &mut dyn FnMut() -> io::Result<String>,
) -> Result<Command, String> {
    let _ = (DEFAULT_PROVIDER, DEFAULT_TIMEOUT_SECS, MAX_TOOL_LOOPS);
    todo!("{args:?} {:?} {:?}", env("x"), stdin().is_ok())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let env = |name: &str| std::env::var(name).ok();
    let mut read_stdin = || {
        let mut text = String::new();
        io::stdin().read_to_string(&mut text)?;
        Ok(text)
    };
    match parse_args(&args, &env, &mut read_stdin) {
        Ok(Command::Help) => {
            println!("{}", usage());
            ExitCode::SUCCESS
        }
        Ok(Command::Version) => {
            println!("draggy {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Ok(Command::Run(options)) => ExitCode::from(run::run(&options)),
        Err(message) => {
            eprintln!("draggy: {message}\n\n{}", usage());
            ExitCode::from(USAGE_EXIT)
        }
    }
}
