//! `draggy acp` serves the agent loop to an editor over the Agent Client Protocol, with a catalog provider, the file
//! tools, commands and read-only git.

mod acp;
mod connect;
mod hooks;
mod host;
mod mcp;
mod model;
mod prompt;
#[cfg_attr(
    not(any(target_os = "linux", target_os = "macos", windows)),
    path = "sandbox_none.rs"
)]
mod sandbox;
mod session;
mod setup;
mod store;
mod stream;
mod tools;

use std::process::ExitCode;
use std::sync::Arc;

use draggy_agent::permissions::PermissionMode;
use draggy_diagnostics::{Config, Diagnostics, SystemClock, TracingBridge};
use draggy_tools::app_data;
use draggy_tools::vm::git_guard::{GitGuard, STATE_FILE};

const USAGE: &str = "Usage: draggy acp [options]
       draggy acp --setup

Speaks the Agent Client Protocol (version {acp}) on stdin and stdout, so an editor such as Zed can run the agent. The
editor sends the prompts and the project folder, and answers the permission questions.

Options:
  -p, --provider <id>    A catalog provider, or one added in the app (default: the running Draggy app)
  -m, --model <id>       Model id (or set DRAGGY_MODEL)
      --base-url <url>   Override the provider's address (needed for `custom`)
      --tools <list>     all, none, or names joined by commas (default: all)
      --mode <mode>      plan, ask, accept-edits, turbo or yolo (default: ask)
      --network          Let commands in the sandbox VM reach the public internet through a proxy
      --max-turns <n>    Most model requests in one prompt
      --system <text>    Extra instructions for the model
      --recipe <file>    Start from a .draggy-recipe file: its prompt, mode and MCP servers
      --recipe-value <name=value>
                         A value for the recipe's prompt, once per value
      --recipe-servers   Also start the recipe's MCP servers, with the variables they name taken from this shell
      --max-tokens <n>   Limit each answer's length
      --temperature <x>  Sampling temperature, 0 to 2
      --timeout <secs>   Stop each prompt after this long, open questions not counted (default: 600)
      --setup            Choose the Draggy app or a provider, save its API key, and exit
  -h, --help             Show this help
  -V, --version          Show the version

Tools: {tools}. {commands}

Modes: plan only reads. ask asks before edits and commands. accept-edits asks only before commands. turbo asks only
before changes outside the project folder, and runs commands in the VM without asking. yolo asks for nothing while
commands go to the VM. Without the VM every command asks first, in every mode but plan. The editor can switch modes.

Without --provider, draggy acp uses the local API of the running Draggy app (Settings > API), or the provider and
model in acp.json in the app's data folder, which draggy acp --setup writes. With one, the key comes from
DRAGGY_API_KEY, <PROVIDER>_API_KEY such as OPENAI_API_KEY, or the keys saved in the app or by --setup.";

const DEFAULT_TIMEOUT_SECS: u64 = 600;
const USAGE_EXIT: u8 = 2;

#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Version,
    Setup,
    Acp(Box<Options>),
}

/// The flags of `draggy acp`, shared by every session the editor opens.
#[derive(Debug, Clone, PartialEq)]
struct Options {
    /// `None` uses `acp.json` or the running app; see `connect`.
    provider: Option<String>,
    /// `None` reads DRAGGY_MODEL, then what the provider or the app offers.
    model: Option<String>,
    base_url: Option<String>,
    system: Option<String>,
    max_tokens: Option<i64>,
    temperature: Option<f64>,
    timeout_secs: u64,
    tools: Vec<String>,
    mode: PermissionMode,
    network: bool,
    max_turns: Option<usize>,
    /// The MCP servers a `--recipe` adds to every session, next to the editor's own.
    recipe_servers: Vec<(String, draggy_recipe::Server)>,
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
        "Commands run in a WSL container that sees only the project folder once the Draggy app has set up its sandbox; until then none run."
    } else if cfg!(any(
        target_os = "linux",
        all(target_os = "macos", target_arch = "aarch64")
    )) {
        "Commands run in a VM that sees only the project folder once the Draggy app has set up its sandbox; until then they run on this computer as you, after you allow each one."
    } else {
        "Commands run on this computer as you, with no sandbox, after you allow each one."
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

/// Every mode by the id `--mode` and the editor use, with the name and description the editor shows.
pub(crate) const MODES: [(&str, PermissionMode, &str, &str); 5] = [
    (
        "plan",
        PermissionMode::Plan,
        "Plan",
        "Reads the project and changes nothing.",
    ),
    (
        "ask",
        PermissionMode::Ask,
        "Ask",
        "Asks before every edit and every command.",
    ),
    (
        "accept-edits",
        PermissionMode::AcceptEdits,
        "Accept edits",
        "Edits without asking, and asks before commands.",
    ),
    (
        "turbo",
        PermissionMode::Turbo,
        "Turbo",
        "Edits the project and runs commands in the sandbox without asking. Asks before anything outside them.",
    ),
    (
        "yolo",
        PermissionMode::Auto,
        "YOLO",
        "Asks for nothing. Commands still run in the sandbox when it is set up.",
    ),
];

pub(crate) fn mode_of(text: &str) -> Result<PermissionMode, String> {
    MODES
        .iter()
        .find(|(id, ..)| *id == text)
        .map(|(_, mode, ..)| *mode)
        .ok_or_else(|| {
            format!("--mode must be plan, ask, accept-edits, turbo or yolo, not `{text}`")
        })
}

/// The id `--mode` and the editor know a mode by.
pub(crate) fn mode_id(mode: PermissionMode) -> &'static str {
    MODES
        .iter()
        .find(|(_, known, ..)| *known == mode)
        .map_or("ask", |(id, ..)| id)
}

/// Reads the arguments after the program name.
fn parse_args(args: &[String]) -> Result<Command, String> {
    match args.first().map(String::as_str) {
        Some("-h" | "--help" | "help") => return Ok(Command::Help),
        Some("-V" | "--version") => return Ok(Command::Version),
        Some("acp") => {}
        Some(other) => {
            return Err(format!(
                "Unknown command `{other}`. draggy has one command: `draggy acp`."
            ));
        }
        None => return Err("Missing command. Try `draggy acp`.".to_owned()),
    }

    let mut provider = None;
    let mut model = None;
    let mut base_url = None;
    let mut system = None;
    let mut max_tokens = None;
    let mut temperature = None;
    let mut timeout_secs = DEFAULT_TIMEOUT_SECS;
    let mut tools = None;
    let mut mode = PermissionMode::Ask;
    let mut network = false;
    let mut max_turns = None;
    let mut setup = false;
    let mut mode_given = false;
    let mut recipe_path = None;
    let mut recipe_values = serde_json::Map::new();
    let mut with_servers = false;

    let mut index = 1;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "-h" | "--help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            "-p" | "--provider" => provider = Some(value_of(arg, args, &mut index)?.to_owned()),
            "-m" | "--model" => model = Some(value_of(arg, args, &mut index)?.to_owned()),
            "--base-url" => base_url = Some(value_of(arg, args, &mut index)?.to_owned()),
            "--system" => system = Some(value_of(arg, args, &mut index)?.to_owned()),
            "--tools" => tools = Some(tools::choose(value_of(arg, args, &mut index)?)?),
            "--mode" => {
                mode = mode_of(value_of(arg, args, &mut index)?)?;
                mode_given = true;
            }
            "--recipe-servers" => with_servers = true,
            "--recipe" => recipe_path = Some(value_of(arg, args, &mut index)?.to_owned()),
            "--recipe-value" => {
                let text = value_of(arg, args, &mut index)?;
                let (name, value) = text
                    .split_once('=')
                    .ok_or_else(|| format!("--recipe-value takes name=value, not `{text}`"))?;
                recipe_values.insert(name.trim().to_owned(), value.into());
            }
            "--network" => network = true,
            "--setup" => setup = true,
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
            _ if arg.starts_with('-') => return Err(format!("Unknown option `{arg}`.")),
            _ => {
                return Err(format!(
                    "`draggy acp` takes no prompt, but got `{arg}`: the editor sends the prompts and the folder."
                ));
            }
        }
        index += 1;
    }

    // An editor runs the auth method by appending `--setup` to the command it already has, session options included.
    if setup {
        return Ok(Command::Setup);
    }

    let tools = match tools {
        Some(tools) => tools,
        None => tools::choose("all")?,
    };

    let mut recipe_servers = Vec::new();
    if let Some(path) = recipe_path {
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("Could not read the recipe {path}: {error}"))?;
        let recipe = draggy_recipe::parse(&text)?;
        let prompt = recipe.render(&recipe_values)?;
        let mut note = format!("Recipe \"{}\":\n{prompt}", recipe.name);
        if !recipe.skills.is_empty() {
            note.push_str(&format!(
                "\n\nThe recipe was made with these skills, which draggy acp does not load: {}.",
                recipe.skills.join(", ")
            ));
        }
        system = Some(match system {
            Some(system) => format!("{system}\n\n{note}"),
            None => note,
        });
        if !mode_given {
            mode = recipe_mode(recipe.permission_mode);
        }
        if with_servers {
            recipe_servers = recipe.mcp_servers.into_iter().collect();
        }
    } else if !recipe_values.is_empty() || with_servers {
        return Err("--recipe-value and --recipe-servers need --recipe.".to_owned());
    }

    Ok(Command::Acp(Box::new(Options {
        provider,
        model,
        base_url,
        system,
        max_tokens,
        temperature,
        timeout_secs,
        tools,
        mode,
        network,
        max_turns,
        recipe_servers,
    })))
}

/// The mode a recipe asks for. Recipes never ask for turbo or yolo.
fn recipe_mode(mode: draggy_recipe::Mode) -> PermissionMode {
    match mode {
        draggy_recipe::Mode::Plan => PermissionMode::Plan,
        draggy_recipe::Mode::Ask => PermissionMode::Ask,
        draggy_recipe::Mode::AcceptEdits => PermissionMode::AcceptEdits,
    }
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
    match parse_args(&args) {
        Ok(Command::Help) => {
            println!("{}", usage());
            ExitCode::SUCCESS
        }
        Ok(Command::Version) => {
            println!("draggy {}", version());
            ExitCode::SUCCESS
        }
        Ok(Command::Setup) => setup::run(),
        Ok(Command::Acp(options)) => {
            if let Err(message) = load_git_state() {
                eprintln!("draggy: {message}");
                return ExitCode::FAILURE;
            }
            start_log();
            acp::serve(&options)
        }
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

    fn parse(args: &[&str]) -> Result<Command, String> {
        parse_args(&strings(args))
    }

    fn options(args: &[&str]) -> Options {
        match parse(args) {
            Ok(Command::Acp(options)) => *options,
            other => panic!("expected acp, got {other:?}"),
        }
    }

    #[test]
    fn defaults_are_every_tool_in_ask_mode() {
        let parsed = options(&["acp"]);
        assert_eq!(parsed.provider, None);
        assert_eq!(parsed.model, None);
        assert_eq!(parsed.tools, tools::choose("all").unwrap());
        assert_eq!(parsed.mode, PermissionMode::Ask);
        assert_eq!(parsed.max_turns, None);
        assert_eq!(parsed.timeout_secs, DEFAULT_TIMEOUT_SECS);
        assert!(!parsed.network);
    }

    #[test]
    fn a_recipe_sets_the_prompt_and_mode_and_its_servers_only_when_asked() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("fix.draggy-recipe");
        std::fs::write(
            &path,
            r#"{"draggyRecipe":1,"name":"Fix","prompt":"Fix issue {{issue}}.","parameters":[{"name":"issue"}],"skills":["triage"],"permissionMode":"plan","mcpServers":{"gh":{"command":"gh-mcp"}}}"#,
        )
        .unwrap();
        let path = path.to_string_lossy().into_owned();
        let parsed = options(&[
            "acp",
            "--system",
            "Be brief.",
            "--recipe",
            &path,
            "--recipe-value",
            "issue=42",
        ]);
        let system = parsed.system.unwrap();
        assert!(system.starts_with("Be brief.\n\nRecipe \"Fix\":\nFix issue 42."));
        assert!(system.contains("triage"));
        assert_eq!(parsed.mode, PermissionMode::Plan);
        assert!(parsed.recipe_servers.is_empty());

        let parsed = options(&[
            "acp",
            "--mode",
            "ask",
            "--recipe",
            &path,
            "--recipe-value",
            "issue=1",
            "--recipe-servers",
        ]);
        assert_eq!(parsed.mode, PermissionMode::Ask);
        assert_eq!(parsed.recipe_servers.len(), 1);

        assert!(
            parse(&["acp", "--recipe", &path])
                .unwrap_err()
                .contains("issue")
        );
        assert!(parse(&["acp", "--recipe-value", "a=b"]).is_err());
    }

    #[test]
    fn the_agent_flags_are_read() {
        let parsed = options(&[
            "acp",
            "-m",
            "x",
            "--tools",
            "read_file",
            "--mode",
            "yolo",
            "--max-turns",
            "3",
            "--timeout",
            "30",
            "--network",
        ]);
        assert_eq!(parsed.tools, ["read_file"]);
        assert_eq!(parsed.mode, PermissionMode::Auto);
        assert_eq!(parsed.max_turns, Some(3));
        assert_eq!(parsed.timeout_secs, 30);
        assert!(parsed.network);
        assert_eq!(
            options(&["acp", "-m", "x", "--mode", "accept-edits"]).mode,
            PermissionMode::AcceptEdits
        );
        assert!(
            options(&["acp", "-m", "x", "--tools", "none"])
                .tools
                .is_empty()
        );
    }

    #[test]
    fn every_mode_reads_back_to_its_id_and_unknown_ones_are_usage_errors() {
        assert_eq!(
            options(&["acp", "--mode", "turbo"]).mode,
            PermissionMode::Turbo
        );
        for (id, mode, ..) in MODES {
            assert_eq!(mode_of(id), Ok(mode));
            assert_eq!(mode_id(mode), id);
        }
        assert!(
            parse(&["acp", "-m", "x", "--mode", "auto"])
                .unwrap_err()
                .contains("turbo")
        );
        assert!(parse(&["acp", "-m", "x", "--tools", "browser_click"]).is_err());
        assert!(parse(&["acp", "-m", "x", "--max-turns", "0"]).is_err());
    }

    #[test]
    fn provider_and_model_wait_for_the_session_to_be_chosen() {
        let parsed = options(&["acp", "-p", "openai", "-m", "gpt"]);
        assert_eq!(parsed.provider.as_deref(), Some("openai"));
        assert_eq!(parsed.model.as_deref(), Some("gpt"));
    }

    #[test]
    fn bad_values_and_unknown_flags_are_usage_errors() {
        assert!(parse(&["acp", "-m", "x", "--max-tokens", "0"]).is_err());
        assert!(parse(&["acp", "-m", "x", "--temperature", "3"]).is_err());
        assert!(parse(&["acp", "-m", "x", "--timeout", "abc"]).is_err());
        assert!(
            parse(&["acp", "-m", "x", "--bogus"])
                .unwrap_err()
                .contains("--bogus")
        );
        assert!(
            parse(&["acp", "--model"])
                .unwrap_err()
                .contains("needs a value")
        );
    }

    #[test]
    fn acp_takes_no_prompt_or_folder() {
        for wrong in [
            &["acp", "-m", "x", "hi"][..],
            &["acp", "-m", "x", "-"],
            &["acp", "-m", "x", "--cwd", "proj"],
            &["acp", "-m", "x", "--json"],
            &["acp", "-m", "x", "--output", "text"],
        ] {
            assert!(parse(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn acp_is_the_only_command() {
        for removed in ["run", "sandbox", "frobnicate"] {
            let error = parse(&[removed, "-m", "x"]).unwrap_err();
            assert!(
                error.contains(&format!("Unknown command `{removed}`")),
                "{error}"
            );
            assert!(error.contains("draggy acp"), "{error}");
        }
        assert!(
            parse(&[])
                .unwrap_err()
                .contains("Missing command. Try `draggy acp`.")
        );
    }

    #[test]
    fn help_and_version_win() {
        assert_eq!(parse(&["--help"]), Ok(Command::Help));
        assert_eq!(parse(&["-h"]), Ok(Command::Help));
        assert_eq!(parse(&["help"]), Ok(Command::Help));
        assert_eq!(parse(&["-V"]), Ok(Command::Version));
        assert_eq!(parse(&["acp", "--version"]), Ok(Command::Version));
        assert_eq!(parse(&["acp", "--help"]), Ok(Command::Help));
        let help = usage();
        assert!(help.contains("draggy acp"), "{help}");
        assert!(help.contains("read_file, write_file"), "{help}");
        for gone in ["draggy run", "draggy sandbox", "--output", "Exit codes"] {
            assert!(!help.contains(gone), "{gone} in {help}");
        }
    }

    #[test]
    fn setup_follows_the_session_options_and_help_still_wins() {
        for with_options in [
            &["acp", "--setup"][..],
            &["acp", "--tools", "read_file", "--setup"],
            &[
                "acp", "-p", "openai", "-m", "x", "--mode", "turbo", "--setup",
            ],
            &["acp", "--setup", "--network"],
        ] {
            assert_eq!(parse(with_options), Ok(Command::Setup), "{with_options:?}");
        }
        assert_eq!(parse(&["acp", "--setup", "--help"]), Ok(Command::Help));
        assert_eq!(
            parse(&["acp", "--version", "--setup"]),
            Ok(Command::Version)
        );
        for wrong in [
            &["acp", "--bogus", "--setup"][..],
            &["acp", "--tools", "nope", "--setup"],
            &["acp", "acp", "--setup"],
        ] {
            assert!(parse(wrong).is_err(), "{wrong:?}");
        }
        assert!(parse(&["setup"]).is_err());
        let help = usage();
        assert!(help.contains("draggy acp --setup"), "{help}");
        assert!(!help.contains(['\u{2013}', '\u{2014}']), "{help}");
    }

    #[test]
    fn the_version_is_the_apps_build_number() {
        assert_eq!(version_of(Some("19")), "build 19");
        assert_eq!(version_of(Some("")), "dev build");
        assert_eq!(version_of(None), "dev build");
    }
}
