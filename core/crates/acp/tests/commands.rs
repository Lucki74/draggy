//! The built `draggy` binary: `acp` is its one command, beside `--help` and `--version`, and the commands it used to
//! have are usage errors.

use std::path::Path;

use draggy_tools::spawn::spawn_task_blocking;

struct Ran {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn draggy(args: &[&str]) -> Ran {
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let output = spawn_task_blocking(
        Path::new(env!("CARGO_BIN_EXE_draggy")),
        &args,
        Path::new("."),
        std::env::vars_os(),
    )
    .expect("start draggy")
    .wait_with_output()
    .expect("draggy ran");
    Ran {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

#[test]
fn help_names_acp_as_the_only_command() {
    for flag in ["--help", "-h", "help"] {
        let ran = draggy(&[flag]);
        assert_eq!(ran.code, Some(0), "{flag}: {}", ran.stderr);
        assert!(
            ran.stdout.starts_with("Usage: draggy acp"),
            "{}",
            ran.stdout
        );
        assert!(
            ran.stdout.contains("Agent Client Protocol"),
            "{}",
            ran.stdout
        );
        for gone in [
            "draggy run",
            "draggy sandbox",
            "--output",
            "stream-json",
            "Exit codes",
        ] {
            assert!(!ran.stdout.contains(gone), "{gone} in {}", ran.stdout);
        }
    }
}

#[test]
fn version_prints_the_build() {
    for flag in ["--version", "-V"] {
        let ran = draggy(&[flag]);
        assert_eq!(ran.code, Some(0), "{flag}: {}", ran.stderr);
        assert!(ran.stdout.starts_with("draggy "), "{}", ran.stdout);
        assert!(ran.stdout.contains("build"), "{}", ran.stdout);
    }
}

#[test]
fn removed_and_unknown_commands_are_usage_errors() {
    for args in [
        &["run", "hello", "-m", "x"][..],
        &["sandbox"],
        &["sandbox", "install"],
        &["sandbox", "tier", "minimal"],
        &["frobnicate"],
    ] {
        let ran = draggy(args);
        assert_eq!(ran.code, Some(2), "{args:?}: {}", ran.stderr);
        assert!(
            ran.stderr
                .contains(&format!("draggy: Unknown command `{}`", args[0])),
            "{}",
            ran.stderr
        );
        assert!(ran.stderr.contains("Usage: draggy acp"), "{}", ran.stderr);
        assert!(ran.stdout.is_empty(), "{}", ran.stdout);
    }
    let ran = draggy(&[]);
    assert_eq!(ran.code, Some(2));
    assert!(ran.stderr.contains("Missing command. Try `draggy acp`."));
}

#[test]
fn acp_refuses_a_prompt_on_the_command_line() {
    let ran = draggy(&["acp", "-m", "x", "say hi"]);
    assert_eq!(ran.code, Some(2), "{}", ran.stderr);
    assert!(ran.stderr.contains("takes no prompt"), "{}", ran.stderr);
}
