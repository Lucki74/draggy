//! The note the model reads when background tasks ended while it was busy. Port of `describeEnded` in
//! `src/tools/tasks.ts`.

use serde::{Deserialize, Serialize};

use crate::js::trim_js;

/// Where a background task stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Running,
    Exited,
    Failed,
    Stopped,
}

/// A task that ended since the model last looked, handed over once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskInboxItem {
    pub uid: String,
    pub id: String,
    pub command: String,
    pub status: TaskStatus,
    pub exit_code: Option<i64>,
    pub duration_ms: f64,
    pub tail: String,
}

/// The English text for the keys `describe_ended` reads, for a translator that does not know them.
pub fn english_ended(key: &str) -> Option<&'static str> {
    Some(match key {
        "endedHeading" => "[Background tasks ended]",
        "endedMore" => "Read more with task_output if you need it.",
        "endedStopped" => "was stopped",
        "endedFinished" => "finished with exit code 0",
        "endedFailed" => "failed",
        "endedFailedCode" => "failed with exit code {code}",
        "endedLastOutput" => "Last output:",
        "endedLine" => "Task {id} ({command}) {state} after {time}.",
        _ => return None,
    })
}

/// `seconds`: `12s`, `3m 4s` or `1h 2m`.
pub fn format_duration(ms: f64) -> String {
    // JavaScript's Math.round is floor(x + 0.5).
    let total = (ms / 1000.0 + 0.5).floor().max(0.0) as u64;
    if total < 60 {
        return format!("{total}s");
    }
    let minutes = total / 60;
    if minutes < 60 {
        format!("{minutes}m {}s", total % 60)
    } else {
        format!("{}h {}m", minutes / 60, minutes % 60)
    }
}

/// `describeEnded`: one line per task, with its last output when it left any. `text` is the app's translator.
pub fn describe_ended(items: &[TaskInboxItem], text: &dyn Fn(&str) -> String) -> String {
    let fill_in = |key: &str, values: &[(&str, &str)]| {
        values.iter().fold(text(key), |line, (name, value)| {
            line.replace(&format!("{{{name}}}"), value)
        })
    };
    let lines: Vec<String> = items
        .iter()
        .map(|item| {
            let state = match (item.status, item.exit_code) {
                (TaskStatus::Stopped, _) => text("endedStopped"),
                (TaskStatus::Exited, _) => text("endedFinished"),
                (_, Some(code)) => fill_in("endedFailedCode", &[("code", &code.to_string())]),
                (_, None) => text("endedFailed"),
            };
            let time = format_duration(item.duration_ms);
            let head = fill_in(
                "endedLine",
                &[
                    ("id", &item.id),
                    ("command", &item.command),
                    ("state", &state),
                    ("time", &time),
                ],
            );
            let tail = trim_js(&item.tail);
            if tail.is_empty() {
                head
            } else {
                format!("{head}\n{}\n{tail}", text("endedLastOutput"))
            }
        })
        .collect();
    format!(
        "{}\n{}\n{}",
        text("endedHeading"),
        lines.join("\n\n"),
        text("endedMore")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn english(key: &str) -> String {
        english_ended(key).unwrap_or(key).to_string()
    }

    fn item(
        id: &str,
        status: TaskStatus,
        exit_code: Option<i64>,
        ms: f64,
        tail: &str,
    ) -> TaskInboxItem {
        TaskInboxItem {
            uid: format!("u-{id}"),
            id: id.to_string(),
            command: "npm test".to_string(),
            status,
            exit_code,
            duration_ms: ms,
            tail: tail.to_string(),
        }
    }

    #[test]
    fn durations_read_like_the_reference() {
        assert_eq!(format_duration(-20.0), "0s");
        assert_eq!(format_duration(1499.0), "1s");
        assert_eq!(format_duration(1500.0), "2s");
        assert_eq!(format_duration(184_000.0), "3m 4s");
        assert_eq!(format_duration(3_720_000.0), "1h 2m");
    }

    #[test]
    fn each_ended_task_is_one_line_with_its_output() {
        let items = [
            item("t1", TaskStatus::Exited, Some(0), 12_000.0, "  ok\n"),
            item("t2", TaskStatus::Failed, Some(2), 3_000.0, ""),
            item("t3", TaskStatus::Failed, None, 0.0, ""),
            item("t4", TaskStatus::Stopped, None, 65_000.0, "partial"),
        ];
        assert_eq!(
            describe_ended(&items, &english),
            "[Background tasks ended]\n\
             Task t1 (npm test) finished with exit code 0 after 12s.\nLast output:\nok\n\n\
             Task t2 (npm test) failed with exit code 2 after 3s.\n\n\
             Task t3 (npm test) failed after 0s.\n\n\
             Task t4 (npm test) was stopped after 1m 5s.\nLast output:\npartial\n\
             Read more with task_output if you need it."
        );
    }

    #[test]
    fn an_inbox_item_reads_the_app_json() {
        let parsed: TaskInboxItem = serde_json::from_str(
            r#"{"uid":"u","id":"t1","command":"ls","status":"failed","exitCode":null,"durationMs":5,"tail":""}"#,
        )
        .unwrap();
        assert_eq!(parsed.status, TaskStatus::Failed);
        assert_eq!(parsed.exit_code, None);
    }
}
