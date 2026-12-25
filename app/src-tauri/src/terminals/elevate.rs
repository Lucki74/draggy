//! One command as administrator, behind the Windows UAC prompt. Its output comes back through a named pipe, since an
//! elevated process cannot inherit this one's handles.

use std::path::Path;
use std::time::{Duration, Instant};

#[cfg(windows)]
use draggy_tools::elevated::{OutputPipe, cmd_args, cmd_path};
use draggy_tools::shell::{Clipped, timeout_for};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::diag;

const SCOPE: &str = "proc.elevate";

/// The exit code Windows gives when the UAC prompt is declined.
pub const DECLINED: i64 = 1223;

/// How the elevated run ended.
#[cfg_attr(not(windows), allow(dead_code))]
enum Ended {
    Exit(i64),
    Declined,
    TimedOut,
    Failed(String),
}

/// Starts `program` hidden through the UAC prompt with ShellExecuteEx and waits for it. No PowerShell in between,
/// since a hidden PowerShell with an encoded command is what antivirus heuristics flag.
#[cfg(windows)]
fn elevate_and_wait(program: &str, args: &str, limit: Duration) -> Ended {
    use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
        ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::{HSTRING, PCWSTR, w};

    let file = HSTRING::from(program);
    let params = HSTRING::from(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: u32::try_from(std::mem::size_of::<SHELLEXECUTEINFOW>()).unwrap_or(0),
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `info` and the strings it points to live until the call returns.
    if let Err(error) = unsafe { ShellExecuteExW(&raw mut info) } {
        if error.code() == ERROR_CANCELLED.to_hresult() {
            return Ended::Declined;
        }
        return Ended::Failed(error.message());
    }
    let process = info.hProcess;
    if process.is_invalid() {
        return Ended::Failed("The administrator run did not start.".into());
    }
    let millis = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: `process` is the handle ShellExecuteEx returned, closed once below.
    let ended = unsafe {
        if WaitForSingleObject(process, millis) == WAIT_OBJECT_0 {
            let mut code = 0u32;
            match GetExitCodeProcess(process, &raw mut code) {
                Ok(()) => Ended::Exit(i64::from(code)),
                Err(error) => Ended::Failed(error.message()),
            }
        } else {
            Ended::TimedOut
        }
    };
    // SAFETY: as above.
    let _ = unsafe { CloseHandle(process) };
    ended
}

#[cfg(not(windows))]
fn elevate_and_wait(_program: &str, _args: &str, _limit: Duration) -> Ended {
    Ended::Failed("Administrator rights are only available on Windows.".into())
}

/// Runs `command` through an elevated cmd. The error is one for the user, and then nothing ran.
#[cfg(windows)]
async fn run_command(
    command: &str,
    cwd: &Path,
    limit: Duration,
) -> Result<(Ended, Clipped), String> {
    let not_started = || "The administrator run could not start.".to_owned();
    let mut token = [0u8; 16];
    getrandom::fill(&mut token).map_err(|_| not_started())?;
    let pipe = OutputPipe::open(&hex(&token)).map_err(|_| not_started())?;
    let cmd = cmd_path();
    let args = cmd_args(&cmd, cwd, command, pipe.name()).map_err(|error| error.to_string())?;
    let program = cmd.display().to_string();
    let run = tokio::task::spawn_blocking(move || elevate_and_wait(&program, &args, limit));
    let (ended, output) = pipe.collect(run).await;
    let ended = ended.unwrap_or_else(|error| Ended::Failed(error.to_string()));
    Ok((ended, output))
}

#[cfg(not(windows))]
async fn run_command(
    _command: &str,
    _cwd: &Path,
    _limit: Duration,
) -> Result<(Ended, Clipped), String> {
    Err("Administrator rights are only available on Windows.".into())
}

/// Runs `program` with `args` as administrator, as the installer's `ExecShellWait "runas"` does: its exit code, with
/// a declined prompt as `DECLINED`. No output, since an elevated process cannot share pipes.
#[cfg_attr(not(windows), allow(dead_code))]
pub async fn run_program(
    program: &Path,
    args: &str,
    limit: Duration,
) -> Result<(Option<i32>, String), String> {
    let (file, params) = (program.display().to_string(), args.to_owned());
    let ended = tokio::task::spawn_blocking(move || elevate_and_wait(&file, &params, limit))
        .await
        .unwrap_or_else(|error| Ended::Failed(error.to_string()));
    match ended {
        Ended::Exit(code) => Ok((i32::try_from(code).ok(), format!("exit code {code:#x}"))),
        Ended::Declined => Ok((i32::try_from(DECLINED).ok(), String::new())),
        Ended::TimedOut => Err(format!(
            "{} {args} did not finish in {} min.",
            program.display(),
            limit.as_secs() / 60
        )),
        Ended::Failed(error) => Err(error),
    }
}

fn refused(error: &str) -> Value {
    json!({ "success": false, "error": error })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A command is never logged: only its length and a short hash, so one run can be matched up later.
fn fingerprint(text: &str) -> Value {
    let digest = Sha256::digest(text.as_bytes());
    json!({ "cmdLen": text.chars().count(), "cmdHash": hex(&digest[..4]) })
}

/// Runs `command` in `cwd` as administrator. Resolves with the same shape the renderer reads for a foreground run.
pub async fn run_elevated(command: &str, cwd: &Path, timeout_ms: Option<f64>) -> Value {
    let text = command.trim();
    if !cfg!(windows) {
        if let Some(diag) = diag() {
            diag.debug(SCOPE, "refused", Some(json!({ "reason": "not-windows" })));
        }
        return refused("Administrator rights are only available on Windows.");
    }
    if text.is_empty() {
        if let Some(diag) = diag() {
            diag.debug(SCOPE, "refused", Some(json!({ "reason": "empty-command" })));
        }
        return refused("No command was given.");
    }
    if !cwd.exists() {
        if let Some(diag) = diag() {
            diag.warn(
                SCOPE,
                "refused",
                Some(json!({ "reason": "no-project-folder" })),
            );
        }
        return refused("The project folder is not available.");
    }
    let mut data = fingerprint(text);
    let limit = timeout_for(timeout_ms);
    data["timeoutMs"] = json!(u64::try_from(limit.as_millis()).unwrap_or(u64::MAX));
    if let Some(diag) = diag() {
        diag.debug(SCOPE, "request", Some(data.clone()));
    }
    let started = Instant::now();
    let (ended, clipped) = match run_command(text, cwd, limit).await {
        Ok(ran) => ran,
        Err(error) => return refused(&error),
    };
    let (code, timed_out, declined_prompt) = match ended {
        Ended::Exit(code) => (Some(code), false, false),
        Ended::Declined => (Some(DECLINED), false, true),
        Ended::TimedOut => (None, true, false),
        Ended::Failed(error) => {
            if let Some(diag) = diag() {
                diag.error(
                    SCOPE,
                    "could not start the elevated shell",
                    Some(json!({ "cmdLen": data["cmdLen"], "cmdHash": data["cmdHash"] })),
                );
            }
            return refused(&error);
        }
    };

    let declined = declined_prompt || (code == Some(DECLINED) && clipped.text.is_empty());
    let dur_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if let Some(diag) = diag() {
        let mut logged = data.clone();
        logged["durMs"] = json!(dur_ms);
        logged["exitCode"] = json!(code);
        if declined {
            diag.warn(SCOPE, "UAC prompt declined", Some(logged));
        } else if timed_out {
            diag.warn(SCOPE, "timed out", Some(logged));
        } else if code == Some(0) {
            logged["outputLen"] = json!(clipped.text.len());
            logged["truncated"] = json!(clipped.truncated);
            diag.info(SCOPE, "finished", Some(logged));
        } else {
            logged["truncated"] = json!(clipped.truncated);
            diag.warn(SCOPE, "finished with error", Some(logged));
        }
    }
    let mut result = json!({
        "success": !timed_out && !declined && code == Some(0),
        "exitCode": code,
        "timedOut": timed_out,
        "declined": declined,
        "elevated": true,
        "output": if declined { String::new() } else { clipped.text },
        "truncated": clipped.truncated,
        "shell": "cmd",
        "durationMs": dur_ms,
    });
    if declined {
        result["error"] = json!("The user declined the administrator prompt.");
    }
    result
}
