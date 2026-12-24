//! The GitHub tools against recorded API responses: what each sends, what the model reads back, that the token never
//! shows, and that posting is asked for in every mode but YOLO.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use draggy_agent::permissions::{Decision, Grant, PermissionMode, PermissionQuery, decide};
use draggy_agent_tools::github::{
    DevicePoll, GithubApi, GithubGroup, Reply, Repo, RepoSource, device_poll,
};
use draggy_agent_tools::registry::ToolGroup;
use serde_json::{Value, json};

const TOKEN: &str = "gho_recordedSecretToken42";

/// Answers from recorded responses and keeps every call it was given.
#[derive(Default)]
struct Recorded {
    replies: HashMap<String, (u16, String)>,
    calls: Mutex<Vec<(String, Option<Value>)>>,
}

impl Recorded {
    fn on(mut self, call: &str, status: u16, body: Value) -> Self {
        self.replies
            .insert(call.to_owned(), (status, body.to_string()));
        self
    }

    fn on_text(mut self, call: &str, status: u16, body: &str) -> Self {
        self.replies
            .insert(call.to_owned(), (status, body.to_owned()));
        self
    }
}

struct Shared(Arc<Recorded>);

impl GithubApi for Shared {
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply, String> {
        let key = format!("{method} {path}");
        self.0
            .calls
            .lock()
            .unwrap()
            .push((key.clone(), body.cloned()));
        let (status, body) = self
            .0
            .replies
            .get(&key)
            .cloned()
            .ok_or_else(|| format!("no recording for {key}"))?;
        Ok(Reply { status, body })
    }
}

struct Fixed(Option<&'static str>);

impl RepoSource for Fixed {
    fn repo(&self) -> Result<Repo, String> {
        Ok(Repo {
            owner: "acme".to_owned(),
            name: "app".to_owned(),
            branch: self.0.map(str::to_owned),
        })
    }
}

fn group(api: &Arc<Recorded>, branch: Option<&'static str>) -> GithubGroup {
    GithubGroup::new(
        Arc::new(Shared(api.clone())),
        Arc::new(Fixed(branch)),
        Arc::new(|| Some(TOKEN.to_owned())),
    )
}

#[test]
fn pr_create_opens_against_the_default_branch() {
    let api = Arc::new(
        Recorded::default()
            .on(
                "GET /repos/acme/app",
                200,
                json!({ "default_branch": "main" }),
            )
            .on(
                "POST /repos/acme/app/pulls",
                201,
                json!({ "number": 7, "html_url": "https://github.com/acme/app/pull/7" }),
            ),
    );
    let out = group(&api, Some("fix-login")).call("pr_create", &json!({ "title": "Fix login" }));
    assert_eq!(
        out,
        "TOOL RESULT (pr_create):\nOpened pull request #7 (fix-login into main): https://github.com/acme/app/pull/7"
    );
    let calls = api.calls.lock().unwrap();
    let sent = calls[1].1.as_ref().unwrap();
    assert_eq!(sent["head"], "fix-login");
    assert_eq!(sent["base"], "main");
    assert_eq!(sent["draft"], false);
}

#[test]
fn pr_create_says_to_push_an_unknown_branch() {
    let api = Arc::new(Recorded::default().on(
        "POST /repos/acme/app/pulls",
        422,
        json!({ "message": "Validation Failed", "errors": [{ "message": "head invalid" }] }),
    ));
    let out =
        group(&api, Some("wip")).call("pr_create", &json!({ "title": "WIP", "base": "main" }));
    assert!(
        out.starts_with("TOOL ERROR (pr_create): GitHub answered 422."),
        "{out}"
    );
    assert!(out.ends_with("Push branch wip first."), "{out}");
}

#[test]
fn pr_comment_posts_on_the_issue_thread() {
    let api = Arc::new(Recorded::default().on(
        "POST /repos/acme/app/issues/7/comments",
        201,
        json!({ "html_url": "https://github.com/acme/app/pull/7#issuecomment-1" }),
    ));
    let out = group(&api, None).call("pr_comment", &json!({ "number": 7, "body": "Fixed." }));
    assert_eq!(
        out,
        "TOOL RESULT (pr_comment):\nPosted a comment on #7: https://github.com/acme/app/pull/7#issuecomment-1"
    );
    assert_eq!(
        api.calls.lock().unwrap()[0].1,
        Some(json!({ "body": "Fixed." }))
    );
}

#[test]
fn pr_comments_finds_the_branch_pull_request() {
    let api = Arc::new(
        Recorded::default()
            .on(
                "GET /repos/acme/app/pulls?state=open&head=acme:fix-login",
                200,
                json!([{ "number": 7 }]),
            )
            .on(
                "GET /repos/acme/app/pulls/7",
                200,
                json!({
                    "title": "Fix login", "state": "open", "merged": false, "body": "Closes #3",
                    "html_url": "https://github.com/acme/app/pull/7",
                    "user": { "login": "dana" }, "head": { "ref": "fix-login" }, "base": { "ref": "main" }
                }),
            )
            .on(
                "GET /repos/acme/app/issues/7/comments?per_page=100",
                200,
                json!([{ "user": { "login": "lee" }, "created_at": "2026-01-02", "body": "Looks good" }]),
            )
            .on(
                "GET /repos/acme/app/pulls/7/comments?per_page=100",
                200,
                json!([{ "user": { "login": "lee" }, "created_at": "2026-01-02", "path": "src/a.rs", "line": 4, "body": "Rename this" }]),
            ),
    );
    let out = group(&api, Some("fix-login")).call("pr_comments", &json!({}));
    assert!(
        out.starts_with(
            "TOOL RESULT (pr_comments):\n#7 Fix login (open, fix-login into main, by dana)"
        ),
        "{out}"
    );
    assert!(out.contains("- lee (2026-01-02):\nLooks good"), "{out}");
    assert!(
        out.contains("- lee on src/a.rs:4 (2026-01-02):\nRename this"),
        "{out}"
    );
}

#[test]
fn ci_logs_reads_the_failing_step() {
    let log = "2026-01-02T10:00:00.0000000Z ##[group]Run actions/checkout@v4\n\
               2026-01-02T10:00:01.0000000Z fetched\n\
               2026-01-02T10:00:02.0000000Z ##[group]Run npm test\n\
               2026-01-02T10:00:03.0000000Z expected 2 received 3\n\
               2026-01-02T10:00:04.0000000Z ##[error]Process completed with exit code 1.\n";
    let api = Arc::new(
        Recorded::default()
            .on(
                "GET /repos/acme/app/pulls/7",
                200,
                json!({ "title": "Fix", "state": "open", "html_url": "u", "head": { "sha": "abc" } }),
            )
            .on(
                "GET /repos/acme/app/commits/abc/check-runs?per_page=100",
                200,
                json!({ "check_runs": [
                    { "id": 11, "name": "test", "status": "completed", "conclusion": "failure", "html_url": "h", "app": { "slug": "github-actions" } },
                    { "id": 12, "name": "lint", "status": "completed", "conclusion": "success", "html_url": "h", "app": { "slug": "github-actions" } }
                ] }),
            )
            .on_text("GET /repos/acme/app/actions/jobs/11/logs", 200, log),
    );
    let out = group(&api, None).call("ci_logs", &json!({ "number": 7 }));
    assert!(
        out.starts_with("TOOL RESULT (ci_logs):\n1 failing on #7: test."),
        "{out}"
    );
    assert!(out.contains("== test ==\nStep: Run npm test"), "{out}");
    assert!(out.contains("expected 2 received 3"), "{out}");
    assert!(!out.contains("fetched"), "{out}");
}

#[test]
fn issue_read_gives_the_thread() {
    let api = Arc::new(
        Recorded::default()
            .on(
                "GET /repos/acme/app/issues/3",
                200,
                json!({
                    "title": "Login fails", "state": "open", "body": "It fails.", "html_url": "https://github.com/acme/app/issues/3",
                    "user": { "login": "dana" }, "labels": [{ "name": "bug" }]
                }),
            )
            .on("GET /repos/acme/app/issues/3/comments?per_page=100", 200, json!([])),
    );
    let out = group(&api, None).call("issue_read", &json!({ "number": "#3" }));
    assert_eq!(
        out,
        "TOOL RESULT (issue_read):\n#3 Login fails (issue, open, by dana, labels: bug)\nhttps://github.com/acme/app/issues/3\n\nIt fails.\n\nNo comments."
    );
}

#[test]
fn the_token_never_shows() {
    let api = Arc::new(Recorded::default().on(
        "GET /repos/acme/app/issues/3",
        401,
        json!({ "message": format!("Bad credentials: {TOKEN}") }),
    ));
    let out = group(&api, None).call("issue_read", &json!({ "number": 3 }));
    assert!(out.contains("GitHub refused the token"), "{out}");
    assert!(!out.contains(TOKEN), "{out}");

    let signin = Arc::new(Recorded::default().on(
        "POST https://github.com/login/oauth/access_token",
        200,
        json!({ "error": "authorization_pending" }),
    ));
    assert_eq!(
        device_poll(&Shared(signin), "client", "device"),
        DevicePoll::Pending
    );
}

#[test]
fn posting_asks_in_every_mode_but_yolo() {
    let api = Arc::new(Recorded::default());
    let group = group(&api, None);
    let grants = [Grant {
        tool: "pr_create".to_owned(),
        target: None,
    }];
    for name in ["pr_create", "pr_comment"] {
        let spec = group
            .specs()
            .iter()
            .find(|spec| spec.name() == name)
            .unwrap();
        for (mode, want) in [
            (PermissionMode::Ask, Decision::Ask),
            (PermissionMode::AcceptEdits, Decision::Ask),
            (PermissionMode::Turbo, Decision::Ask),
            (PermissionMode::Auto, Decision::Allow),
        ] {
            let verdict = decide(&PermissionQuery {
                mode,
                tool: name,
                annotations: spec.annotations,
                target: None,
                grants: &grants,
                shell: None,
                rules: &[],
                paths: &[],
                named: &draggy_agent::command_paths::CommandPaths::default(),
                host_fallback: false,
                rater: None,
            });
            assert_eq!(verdict.decision, want, "{name} in {mode:?}");
        }
    }
    for name in ["pr_comments", "ci_logs", "issue_read"] {
        let spec = group
            .specs()
            .iter()
            .find(|spec| spec.name() == name)
            .unwrap();
        assert!(spec.annotations.read_only, "{name}");
    }
}
