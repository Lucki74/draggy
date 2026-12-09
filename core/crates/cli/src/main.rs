//! `draggy run` runs the agent loop on one prompt with a catalog provider, the file tools, commands and read-only git,
//! and prints the answer, one JSON result or a stream of events. `draggy acp` serves the same loop to an editor.

mod acp;
mod host;
mod model;
mod run;
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", windows)),
    path = "sandbox_none.rs"
)]
mod sandbox;
mod stream;
mod tools;

use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use draggy_agent::permissions::PermissionMode;
use draggy_diagnostics::{Config, Diagnostics, SystemClock, TracingBridge};
use draggy_tools::app_data;
use draggy_tools::vm::git_guard::{GitGuard, STATE_FILE};
use draggy_tools::vm::setup::SandboxTier;

use crate::stream::Format;

const USAGE: &str = "Usage: draggy run [options] [prompt]
       draggy acp [options]
       draggy sandbox [install [--tier <tier>] [--from <dir>] | tier [<tier>]]

Runs the agent on one prompt in a project folder and prints the answer. Use `-` as the prompt to read it from stdin.

`draggy acp` speaks the Agent Client Protocol (version {acp}) on stdin and stdout, so an editor such as Zed can run
the agent. The editor sends the prompts and the project folder, and answers the permission questions. --output,
--cwd and a prompt do not apply to it; --timeout limits each prompt.

`draggy sandbox` says where commands run. `draggy sandbox install` downloads the guest's image and sets up the VM
that commands then run in: a libkrun VM on Linux, a Virtualization.framework VM on an Apple silicon Mac, a WSL
container on Windows, where it first installs WSL if it is missing, after asking, and Windows then needs a restart.
--from takes the same files from a folder instead. The image comes in tiers of pre-loaded tools: minimal, standard
and full. --tier picks one, and `draggy sandbox tier` lists them or picks one for the next install without downloading.

Options:
  -p, --provider <id>    Catalog provider id (default: ollama)
  -m, --model <id>       Model id (or set DRAGGY_MODEL)
      --base-url <url>   Override the provider's address (needed for `custom`)
      --cwd <dir>        The project folder the tools work in (default: the current folder)
      --tools <list>     all, none, or names joined by commas (default: all)
      --mode <mode>      plan, ask, accept-edits or yolo (default: ask)
      --network          Let commands in the sandbox VM reach the public internet through a proxy
      --max-turns <n>    Most model requests in one run
      --output <format>  text, json or stream-json (default: text)
      --json             Same as --output json
      --system <text>    Extra instructions for the model
      --max-tokens <n>   Limit each answer's length
      --temperature <x>  Sampling temperature, 0 to 2
      --timeout <secs>   Stop the whole run after this long (default: 600)
  -h, --help             Show this help
  -V, --version          Show the version

Tools: {tools}. {commands}

Modes: plan only reads. ask asks before edits and commands. accept-edits asks only before commands. yolo asks for
nothing and runs commands on this computer, never in the VM. Questions are asked on the terminal; when stdin is not
a terminal, a call that needs one is refused.

The key comes from DRAGGY_API_KEY, or <PROVIDER>_API_KEY such as OPENAI_API_KEY. Keys saved in the app are not read.

Exit codes:
  0    done
  1    provider or network failure, or stdout closed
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
    Acp(Box<RunOptions>),
    Sandbox(SandboxCommand),
}

#[derive(Debug, PartialEq)]
enum SandboxCommand {
    Status,
    Install {
        from: Option<PathBuf>,
        tier: Option<SandboxTier>,
    },
    /// Lists the tiers, or with one picks it for the next install.
    Tier(Option<SandboxTier>),
}

#[derive(Debug, Clone, PartialEq)]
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
    network: bool,
    cwd: Option<PathBuf>,
    max_turns: Option<usize>,
    prompt: String,
}

impl RunOptions {
    /// The mode as the flag names it.
    fn mode_name(&self) -> &'static str {
        match self.mode {
            PermissionMode::Plan => "plan",
            PermissionMode::Ask => "ask",
            PermissionMode::AcceptEdits => "accept-edits",
            PermissionMode::Auto => "yolo",
        }
    }
}

/// `build N`, the app's build number, which the release job passes as DRAGGY_BUILD; `dev build` otherwise.
pub(crate) fn version() -> String {
    version_of(option_env!("DRAGGY_BUILD"))
}

fn version_of(build: Option<&str>) -> String {
    match build.filter(|build| !build.is_empty()) {
        Some(build) => format!("build {build}"),
        None => "dev build".to_owned(),
    }
}

/// The help text, with the tool names this system offers read from the table so it cannot drift.
fn usage() -> String {
    let names = tools::choose("all").unwrap_or_default();
    let commands = if cfg!(windows) {
        "Commands run in a WSL container that sees only the project folder once `draggy sandbox install` has set it up, except in yolo, where the CLI runs none."
    } else if cfg!(any(
        target_os = "linux",
        all(target_os = "macos", target_arch = "aarch64")
    )) {
        "Commands run in a VM that sees only the project folder once `draggy sandbox install` has set it up, except in yolo; until then they run on this computer as you."
    } else {
        "Commands run on this computer as you, with no sandbox."
    };
    USAGE
        .replace("{acp}", &acp::PROTOCOL_VERSION.to_string())
        .replace("{tools}", &names.join(", "))
        .replace("{commands}", commands)
}

fn value_of<'a>(flag: &str, args: &'a [String], index: &mut usize) -> Result<&'a str, String> {
    *index += 1;
    args.get(*index)
        .map(String::as_str)
        .ok_or_else(|| format!("{flag} needs a value"))
}

fn positive<T: std::str::FromStr + PartialOrd + Default>(
    flag: &str,
    text: &str,
    what: &str,
) -> Result<T, String> {
    match text.parse::<T>() {
        Ok(value) if value > T::default() => Ok(value),
        _ => Err(format!("{flag} must be {what}, not `{text}`")),
    }
}

fn mode_of(text: &str) -> Result<PermissionMode, String> {
    match text {
        "plan" => Ok(PermissionMode::Plan),
        "ask" => Ok(PermissionMode::Ask),
        "accept-edits" => Ok(PermissionMode::AcceptEdits),
        "yolo" => Ok(PermissionMode::Auto),
        "turbo" => Err(
            "--mode turbo needs the command sandbox the app sets up, which the CLI does not have yet. Use yolo to run commands without asking."
                .to_owned(),
        ),
        other => Err(format!(
            "--mode must be plan, ask, accept-edits or yolo, not `{other}`"
        )),
    }
}

fn format_of(text: &str) -> Result<Format, String> {
    match text {
        "text" => Ok(Format::Text),
        "json" => Ok(Format::Json),
        "stream-json" => Ok(Format::StreamJson),
        other => Err(format!(
            "--output must be text, json or stream-json, not `{other}`"
        )),
    }
}

/// Reads the arguments after the program name. `stdin` runs only when the prompt is `-`.
fn parse_args(
    args: &[String],
    env: &dyn Fn(&str) -> Option<String>,
    stdin: &mut dyn FnMut() -> io::Result<String>,
) -> Result<Command, String> {
    let acp = match args.first().map(String::as_str) {
        Some("-h" | "--help" | "help") => return Ok(Command::Help),
        Some("-V" | "--version") => return Ok(Command::Version),
        Some("run") => false,
        Some("acp") => true,
        Some("sandbox") => return sandbox_args(&args[1..]),
        Some(other) => return Err(format!("Unknown command `{other}`. Try `draggy run`.")),
        None => return Err("Missing command. Try `draggy run \"your prompt\"`.".to_owned()),
    };

    let mut provider = None;
    let mut model = None;
    let mut base_url = None;
    let mut system = None;
    let mut max_tokens = None;
    let mut temperature = None;
    let mut timeout_secs = DEFAULT_TIMEOUT_SECS;
    let mut format = None;
    let mut tools = None;
    let mut mode = PermissionMode::Ask;
    let mut network = false;
    let mut cwd = None;
    let mut max_turns = None;
    let mut words: Vec<&str> = Vec::new();
    let mut from_stdin = false;
    let mut options_done = false;

    let mut index = 1;
    while index < args.len() {
        let arg = args[index].as_str();
        if options_done || !arg.starts_with('-') || arg == "-" {
            if arg == "-" && !options_done {
                from_stdin = true;
            } else {
                words.push(arg);
            }
        } else {
            match arg {
                "--" => options_done = true,
                "-h" | "--help" => return Ok(Command::Help),
                "-V" | "--version" => return Ok(Command::Version),
                "--json" => format = Some(Format::Json),
                "--output" => format = Some(format_of(value_of(arg, args, &mut index)?)?),
                "-p" | "--provider" => provider = Some(value_of(arg, args, &mut index)?.to_owned()),
                "-m" | "--model" => model = Some(value_of(arg, args, &mut index)?.to_owned()),
                "--base-url" => base_url = Some(value_of(arg, args, &mut index)?.to_owned()),
                "--system" => system = Some(value_of(arg, args, &mut index)?.to_owned()),
                "--cwd" => cwd = Some(PathBuf::from(value_of(arg, args, &mut index)?)),
                "--tools" => tools = Some(tools::choose(value_of(arg, args, &mut index)?)?),
                "--mode" => mode = mode_of(value_of(arg, args, &mut index)?)?,
                "--network" => network = true,
                "--max-turns" => {
                    max_turns = Some(positive(
                        arg,
                        value_of(arg, args, &mut index)?,
                        "a positive whole number",
                    )?);
                }
                "--max-tokens" => {
                    max_tokens = Some(positive(
                        arg,
                        value_of(arg, args, &mut index)?,
                        "a positive whole number",
                    )?);
                }
                "--temperature" => {
                    let text = value_of(arg, args, &mut index)?;
                    match text.parse::<f64>() {
                        Ok(value) if (0.0..=2.0).contains(&value) => temperature = Some(value),
                        _ => {
                            return Err(format!(
                                "--temperature must be between 0 and 2, not `{text}`"
                            ));
                        }
                    }
                }
                "--timeout" => {
                    timeout_secs = positive(
                        arg,
                        value_of(arg, args, &mut index)?,
                        "a positive number of seconds",
                    )?;
                }
                _ => return Err(format!("Unknown option `{arg}`.")),
            }
        }
        index += 1;
    }

    if acp && (from_stdin || !words.is_empty() || format.is_some() || cwd.is_some()) {
        return Err(
            "`draggy acp` takes no prompt, --output or --cwd: the editor sends the prompts and the folder."
                .to_owned(),
        );
    }
    if from_stdin && !words.is_empty() {
        return Err("Give the prompt as words or as `-`, not both.".to_owned());
    }
    let prompt = if from_stdin {
        stdin().map_err(|error| format!("Could not read stdin: {error}"))?
    } else {
        words.join(" ")
    };
    if prompt.trim().is_empty() && !acp {
        return Err("The prompt is empty. Pass it as words, or use `-` to read stdin.".to_owned());
    }

    let model = model
        .or_else(|| env("DRAGGY_MODEL").filter(|value| !value.trim().is_empty()))
        .ok_or("No model. Pass --model <id> or set DRAGGY_MODEL.")?;
    let tools = match tools {
        Some(tools) => tools,
        None => tools::choose("all")?,
    };

    let options = Box::new(RunOptions {
        provider: provider.unwrap_or_else(|| DEFAULT_PROVIDER.to_owned()),
        model,
        base_url,
        system,
        max_tokens,
        temperature,
        timeout_secs,
        format: format.unwrap_or(Format::Text),
        tools,
        mode,
        network,
        cwd,
        max_turns,
        prompt,
    });
    Ok(if acp {
        Command::Acp(options)
    } else {
        Command::Run(options)
    })
}

const SANDBOX_USAGE: &str = "Use `draggy sandbox`, `draggy sandbox install [--tier <tier>] [--from <dir>]` or `draggy sandbox tier [<tier>]`.";

fn sandbox_args(args: &[String]) -> Result<Command, String> {
    let command = match args {
        [] => SandboxCommand::Status,
        [tier] if tier == "tier" => SandboxCommand::Tier(None),
        [tier, name] if tier == "tier" => SandboxCommand::Tier(Some(sandbox_tier(name)?)),
        [install, flags @ ..] if install == "install" => {
            let (mut from, mut tier) = (None, None);
            let mut flags = flags.iter();
            while let Some(flag) = flags.next() {
                let value = flags.next();
                match (flag.as_str(), value) {
                    ("--from", Some(folder)) if from.is_none() => {
                        from = Some(PathBuf::from(folder));
                    }
                    ("--tier", Some(name)) if tier.is_none() => tier = Some(sandbox_tier(name)?),
                    _ => return Err(SANDBOX_USAGE.to_owned()),
                }
            }
            SandboxCommand::Install { from, tier }
        }
        _ => return Err(SANDBOX_USAGE.to_owned()),
    };
    Ok(Command::Sandbox(command))
}

fn sandbox_tier(name: &str) -> Result<SandboxTier, String> {
    SandboxTier::parse(name)
        .ok_or_else(|| format!("Unknown sandbox tier `{name}`: use minimal, standard or full."))
}

/// Reads the sandbox's git state from the app's data folder before any git call, so a repository a VM guest made stays
/// away from git here too. An unreadable file turns git off by itself; the error is only shown.
fn load_git_state() -> Result<(), String> {
    let file = app_data::data_dir(std::env::var_os("APPDATA"))?.join(STATE_FILE);
    if let Err(off) = GitGuard::global().load(&file) {
        eprintln!("draggy: {off}");
    }
    Ok(())
}

/// Core's warnings and the sandbox's retries go to `logs/cli` in the app's data folder, apart from the app's own files.
fn start_log() {
    let Ok(dir) = app_data::data_dir(std::env::var_os("APPDATA")) else {
        return;
    };
    let pid = draggy_tools::spawn::current_pid();
    let config = Config::from_env(
        |key| std::env::var(key).ok(),
        format!("{pid:08x}"),
        pid,
        true,
        None,
    );
    let clock = Arc::new(SystemClock::default());
    let log = Diagnostics::open(dir.join("logs").join("cli"), config, clock);
    TracingBridge::new(Arc::new(log)).install();
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let env = |name: &str| std::env::var(name).ok();
    let mut read_stdin = || {
        let mut text = String::new();
        io::stdin().read_to_string(&mut text)?;
        Ok(text)
    };
    let command = parse_args(&args, &env, &mut read_stdin);
    if let Ok(Command::Run(_) | Command::Acp(_)) = &command
        && let Err(message) = load_git_state()
    {
        eprintln!("draggy: {message}");
        return ExitCode::FAILURE;
    }
    if let Ok(Command::Run(_) | Command::Acp(_) | Command::Sandbox(_)) = &command {
        start_log();
    }
    match command {
        Ok(Command::Help) => {
            println!("{}", usage());
            ExitCode::SUCCESS
        }
        Ok(Command::Version) => {
            println!("draggy {}", version());
            ExitCode::SUCCESS
        }
        Ok(Command::Run(options)) => ExitCode::from(run::run(&options)),
        Ok(Command::Acp(options)) => ExitCode::from(acp::serve(&options)),
        Ok(Command::Sandbox(command)) => ExitCode::from(match command {
            SandboxCommand::Status => sandbox::status(),
            SandboxCommand::Install { from, tier } => sandbox::install(from.as_deref(), tier),
            SandboxCommand::Tier(tier) => sandbox::tier(tier),
        }),
        Err(message) => {
            eprintln!("draggy: {message}\n\n{}", usage());
            ExitCode::from(USAGE_EXIT)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    fn parse(args: &[&str]) -> Result<Command, String> {
        parse_args(&strings(args), &no_env, &mut || {
            Ok("from stdin\n".to_owned())
        })
    }

    fn options(args: &[&str]) -> RunOptions {
        match parse(args) {
            Ok(Command::Run(options)) => *options,
            other => panic!("expected a run, got {other:?}"),
        }
    }

    #[test]
    fn sandbox_takes_install_a_folder_and_a_tier() {
        let install = |from: Option<&str>, tier| {
            Ok(Command::Sandbox(SandboxCommand::Install {
                from: from.map(PathBuf::from),
                tier,
            }))
        };
        assert_eq!(
            parse(&["sandbox"]),
            Ok(Command::Sandbox(SandboxCommand::Status))
        );
        assert_eq!(parse(&["sandbox", "install"]), install(None, None));
        assert_eq!(
            parse(&["sandbox", "install", "--from", "dl"]),
            install(Some("dl"), None)
        );
        assert_eq!(
            parse(&["sandbox", "install", "--tier", "Standard", "--from", "dl"]),
            install(Some("dl"), Some(SandboxTier::Standard))
        );
        assert_eq!(
            parse(&["sandbox", "install", "--from", "dl", "--tier", "full"]),
            install(Some("dl"), Some(SandboxTier::Full))
        );
        assert_eq!(
            parse(&["sandbox", "tier"]),
            Ok(Command::Sandbox(SandboxCommand::Tier(None)))
        );
        assert_eq!(
            parse(&["sandbox", "tier", "minimal"]),
            Ok(Command::Sandbox(SandboxCommand::Tier(Some(
                SandboxTier::Minimal
            ))))
        );
        let unknown = parse(&["sandbox", "install", "--tier", "office"]).expect_err("unknown");
        assert!(
            unknown.contains("Unknown sandbox tier `office`"),
            "{unknown}"
        );
        for wrong in [
            &["sandbox", "remove"][..],
            &["sandbox", "install", "--tier"],
            &["sandbox", "install", "--from", "a", "--from", "b"],
            &["sandbox", "install", "--tier", "full", "--tier", "minimal"],
            &["sandbox", "install", "--network", "on"],
            &["sandbox", "tier", "full", "now"],
        ] {
            assert!(parse(wrong).is_err(), "{wrong:?}");
        }
        assert!(options(&["run", "hi", "-m", "q", "--network"]).network);
        assert!(!options(&["run", "hi", "-m", "q"]).network);
    }

    #[test]
    fn prompt_words_join_and_options_may_follow() {
        let parsed = options(&["run", "say", "hi", "-m", "qwen", "--json"]);
        assert_eq!(parsed.prompt, "say hi");
        assert_eq!(parsed.model, "qwen");
        assert_eq!(parsed.provider, "ollama");
        assert_eq!(parsed.format, Format::Json);
    }

    #[test]
    fn defaults_are_every_tool_in_ask_mode_as_text() {
        let parsed = options(&["run", "-m", "x", "hi"]);
        assert_eq!(parsed.tools, tools::choose("all").unwrap());
        assert_eq!(parsed.mode, PermissionMode::Ask);
        assert_eq!(parsed.format, Format::Text);
        assert_eq!(parsed.max_turns, None);
        assert_eq!(parsed.cwd, None);
    }

    #[test]
    fn the_agent_flags_are_read() {
        let parsed = options(&[
            "run",
            "-m",
            "x",
            "--tools",
            "read_file",
            "--mode",
            "yolo",
            "--cwd",
            "proj",
            "--max-turns",
            "3",
            "--output",
            "stream-json",
            "hi",
        ]);
        assert_eq!(parsed.tools, ["read_file"]);
        assert_eq!(parsed.mode, PermissionMode::Auto);
        assert_eq!(parsed.mode_name(), "yolo");
        assert_eq!(parsed.cwd, Some(PathBuf::from("proj")));
        assert_eq!(parsed.max_turns, Some(3));
        assert_eq!(parsed.format, Format::StreamJson);
        assert_eq!(
            options(&["run", "-m", "x", "--mode", "accept-edits", "hi"]).mode,
            PermissionMode::AcceptEdits
        );
        assert!(
            options(&["run", "-m", "x", "--tools", "none", "hi"])
                .tools
                .is_empty()
        );
    }

    #[test]
    fn turbo_and_unknown_modes_are_usage_errors() {
        assert!(
            parse(&["run", "-m", "x", "--mode", "turbo", "hi"])
                .unwrap_err()
                .contains("sandbox")
        );
        assert!(parse(&["run", "-m", "x", "--mode", "auto", "hi"]).is_err());
        assert!(parse(&["run", "-m", "x", "--output", "yaml", "hi"]).is_err());
        assert!(parse(&["run", "-m", "x", "--tools", "browser_click", "hi"]).is_err());
        assert!(parse(&["run", "-m", "x", "--max-turns", "0", "hi"]).is_err());
    }

    #[test]
    fn model_falls_back_to_the_environment_and_is_required() {
        let env = |name: &str| (name == "DRAGGY_MODEL").then(|| "llama3".to_owned());
        let parsed = parse_args(&strings(&["run", "hi"]), &env, &mut || Ok(String::new()));
        assert!(matches!(parsed, Ok(Command::Run(ref o)) if o.model == "llama3"));
        assert!(parse(&["run", "hi"]).unwrap_err().contains("No model"));
    }

    #[test]
    fn dash_reads_stdin_and_double_dash_ends_options() {
        assert_eq!(options(&["run", "-m", "x", "-"]).prompt, "from stdin\n");
        assert_eq!(
            options(&["run", "-m", "x", "--", "--json"]).prompt,
            "--json"
        );
        assert!(parse(&["run", "-m", "x", "-", "extra"]).is_err());
    }

    #[test]
    fn empty_prompts_are_refused() {
        assert!(parse(&["run", "-m", "x"]).unwrap_err().contains("empty"));
        let blank = parse_args(&strings(&["run", "-m", "x", "-"]), &no_env, &mut || {
            Ok("  \n".to_owned())
        });
        assert!(blank.unwrap_err().contains("empty"));
    }

    #[test]
    fn bad_values_and_unknown_flags_are_usage_errors() {
        assert!(parse(&["run", "-m", "x", "--max-tokens", "0", "hi"]).is_err());
        assert!(parse(&["run", "-m", "x", "--temperature", "3", "hi"]).is_err());
        assert!(parse(&["run", "-m", "x", "--timeout", "abc", "hi"]).is_err());
        assert!(
            parse(&["run", "-m", "x", "--bogus", "hi"])
                .unwrap_err()
                .contains("--bogus")
        );
        assert!(
            parse(&["run", "-m", "x", "hi", "--model"])
                .unwrap_err()
                .contains("needs a value")
        );
        assert!(parse(&["frobnicate"]).is_err());
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn acp_takes_the_agent_flags_and_no_prompt() {
        match parse(&[
            "acp",
            "-m",
            "x",
            "--mode",
            "accept-edits",
            "--timeout",
            "30",
        ]) {
            Ok(Command::Acp(options)) => {
                assert_eq!(options.mode, PermissionMode::AcceptEdits);
                assert_eq!(options.timeout_secs, 30);
                assert!(options.prompt.is_empty());
            }
            other => panic!("expected acp, got {other:?}"),
        }
        assert!(parse(&["acp", "-m", "x", "hi"]).is_err());
        assert!(parse(&["acp", "-m", "x", "-"]).is_err());
        assert!(parse(&["acp", "-m", "x", "--json"]).is_err());
        assert!(parse(&["acp", "-m", "x", "--cwd", "proj"]).is_err());
        assert!(parse(&["acp"]).unwrap_err().contains("No model"));
    }

    #[test]
    fn help_and_version_win() {
        assert_eq!(parse(&["--help"]), Ok(Command::Help));
        assert_eq!(parse(&["run", "--version"]), Ok(Command::Version));
        assert!(usage().contains("read_file, write_file"));
        assert!(usage().contains("130"));
    }

    #[test]
    fn the_version_is_the_apps_build_number() {
        assert_eq!(version_of(Some("19")), "build 19");
        assert_eq!(version_of(Some("")), "dev build");
        assert_eq!(version_of(None), "dev build");
    }
}
