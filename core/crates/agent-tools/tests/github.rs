//! The GitHub tools against recorded API responses: what each sends, what the model reads back, that the token never
//! shows, and that posting is asked for in every mode but YOLO, and to a repository that may be
//! somebody else's in YOLO too.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use draggy_agent::agent_loop::Destination;
use draggy_agent::permissions::{Decision, Grant, PermissionMode, PermissionQuery, decide};
use draggy_agent_tools::github::{
    DevicePoll, GithubApi, GithubGroup, Reply, Repo, RepoSource, THREAD_CAP, ci_report,
    device_poll, pr_card,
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
            .or_else(|| {
                (key == "GET /repos/acme/app").then(|| {
                    (
                        200,
                        r#"{"default_branch":"main","permissions":{"push":true}}"#.into(),
                    )
                })
            })
            .ok_or_else(|| format!("no recording for {key}"))?;
        Ok(Reply { status, body })
    }
}

struct Fixed(Option<&'static str>);

impl RepoSource for Fixed {
    fn repo(&self) -> Result<Repo, String> {
        Ok(fixed(self.0))
    }
}

fn fixed(branch: Option<&str>) -> Repo {
    Repo {
        owner: "acme".to_owned(),
        name: "app".to_owned(),
        branch: branch.map(str::to_owned),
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
                json!({ "default_branch": "main", "permissions": { "push": true } }),
            )
            .on(
                "POST /repos/acme/app/pulls",
                201,
                json!({ "number": 7, "html_url": "https://github.com/acme/app/pull/7" }),
            ),
    );
    let out =
        group(&api, Some("fix-login")).call("pr_create", &json!({ "title": "Fix login" }), None);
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
    let out = group(&api, Some("wip")).call(
        "pr_create",
        &json!({ "title": "WIP", "base": "main" }),
        None,
    );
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
    let out = group(&api, None).call(
        "pr_comment",
        &json!({ "number": 7, "body": "Fixed." }),
        None,
    );
    assert_eq!(
        out,
        "TOOL RESULT (pr_comment):\nPosted a comment on #7: https://github.com/acme/app/pull/7#issuecomment-1"
    );
    assert_eq!(
        api.calls.lock().unwrap().last().unwrap().1,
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
            )
            .on(
                "GET /repos/acme/app/pulls/7/reviews?per_page=100",
                200,
                json!([
                    { "user": { "login": "lee" }, "submitted_at": "2026-01-02", "state": "COMMENTED", "body": "" },
                    { "user": { "login": "lee" }, "submitted_at": "2026-01-03", "state": "CHANGES_REQUESTED", "body": "Keep the old name." },
                    { "user": { "login": "sam" }, "submitted_at": "2026-01-04", "state": "APPROVED", "body": "" }
                ]),
            ),
    );
    let out = group(&api, Some("fix-login")).call("pr_comments", &json!({}), None);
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
    assert!(
        out.contains(
            "Reviews:\n- lee: changes requested (2026-01-03):\nKeep the old name.\n- sam: approved (2026-01-04)\n"
        ),
        "{out}"
    );
    assert!(!out.contains("lee: commented"), "{out}");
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
            .on(
                "GET /repos/acme/app/commits/abc/status?per_page=100",
                200,
                json!({ "total_count": 0, "statuses": [] }),
            )
            .on_text("GET /repos/acme/app/actions/jobs/11/logs", 200, log),
    );
    let out = group(&api, None).call("ci_logs", &json!({ "number": 7 }), None);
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
    let out = group(&api, None).call("issue_read", &json!({ "number": "#3" }), None);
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
    let out = group(&api, None).call("issue_read", &json!({ "number": 3 }), None);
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
            (PermissionMode::Smart, Decision::Ask),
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

#[test]
fn a_branch_name_is_encoded_in_the_address() {
    let api = Arc::new(
        Recorded::default()
            .on(
                "GET /repos/acme/app/pulls?state=open&head=acme:fix%2F%23123%20%26%2B%C3%A9",
                200,
                json!([{ "number": 7 }]),
            )
            .on(
                "GET /repos/acme/app/pulls/7",
                200,
                json!({ "title": "Fix", "state": "open", "html_url": "u" }),
            ),
    );
    let card = pr_card(&Shared(api), &fixed(Some("fix/#123 &+\u{e9}")), None);
    assert_eq!(card.unwrap().unwrap().number, 7);
}

/// The card looks every 30 seconds, so a request here is one that is repeated all day.
#[test]
fn a_look_of_the_card_takes_four_requests() {
    let expected = [
        "GET /repos/acme/app",
        "GET /repos/acme/app/pulls?state=open&head=acme:fix",
        "GET /repos/acme/app/commits/abc/check-runs?per_page=100",
        "GET /repos/acme/app/commits/abc/status?per_page=100",
    ];
    let api = Arc::new(
        Recorded::default()
            .on(
                expected[1],
                200,
                json!([{ "number": 7, "title": "Fix", "state": "open", "html_url": "u", "draft": true, "head": { "sha": "abc" } }]),
            )
            .on(expected[2], 200, runs(1, 100, 9))
            .on(
                expected[3],
                200,
                json!({ "total_count": 2, "statuses": [{ "id": 21, "context": "deploy", "state": "success" }] }),
            ),
    );
    let card = pr_card(&Shared(api.clone()), &fixed(Some("fix")), None)
        .unwrap()
        .unwrap();
    assert_eq!(
        (card.title.as_str(), card.state.as_str(), card.draft),
        ("Fix", "open", true)
    );
    assert_eq!(card.checks.len(), 101);
    assert_eq!(
        card.unread.as_deref(),
        Some("Only 1 of 2 commit statuses were read."),
        "a page that is not full is the last one"
    );
    let calls = api.calls.lock().unwrap();
    let asked: Vec<_> = calls.iter().map(|(call, _)| call.as_str()).collect();
    assert_eq!(asked, expected);
}

/// Pull request #7 at commit `abc`.
fn at_abc() -> Recorded {
    Recorded::default().on(
        "GET /repos/acme/app/pulls/7",
        200,
        json!({ "title": "Fix", "state": "open", "html_url": "u", "head": { "sha": "abc" } }),
    )
}

/// Page `page` of `total` check runs, each named by its place.
fn runs(page: usize, total: usize, failing: usize) -> Value {
    let runs: Vec<Value> = ((page - 1) * 100..(page * 100).min(total))
        .map(|at| {
            json!({
                "id": at + 1, "name": format!("run {at}"), "status": "completed", "html_url": "h",
                "conclusion": if at == failing { "failure" } else { "success" },
                "app": { "slug": "other" }
            })
        })
        .collect();
    json!({ "total_count": total, "check_runs": runs })
}

#[test]
fn a_red_commit_status_is_a_failing_check() {
    let api = Arc::new(
        at_abc()
            .on(
                "GET /repos/acme/app/commits/abc/check-runs?per_page=100",
                200,
                json!({ "total_count": 1, "check_runs": [
                    { "id": 21, "name": "run 0", "status": "completed", "conclusion": "success", "html_url": "h" }
                ] }),
            )
            .on(
                "GET /repos/acme/app/commits/abc/status?per_page=100",
                200,
                json!({ "total_count": 3, "statuses": [
                    { "id": 21, "context": "jenkins/build", "state": "failure", "target_url": "https://ci.acme.dev/12" },
                    { "id": 22, "context": "coverage", "state": "error", "target_url": null },
                    { "id": 23, "context": "deploy", "state": "pending", "target_url": "https://ci.acme.dev/13" }
                ] }),
            ),
    );
    let out = group(&api, None).call("ci_logs", &json!({ "number": 7 }), None);
    assert!(
        out.starts_with("TOOL RESULT (ci_logs):\n2 failing on #7: jenkins/build, coverage."),
        "{out}"
    );
    assert!(
        out.contains("jenkins/build is not a GitHub Actions job, so there is no log of it here. See https://ci.acme.dev/12"),
        "{out}"
    );
    let card = pr_card(&Shared(api), &fixed(None), Some(7))
        .unwrap()
        .unwrap();
    let shown: Vec<_> = card
        .checks
        .iter()
        .map(|check| (check.name.as_str(), check.status.as_str(), check.failed()))
        .collect();
    assert_eq!(
        shown,
        [
            ("run 0", "completed", false),
            ("jenkins/build", "completed", true),
            ("coverage", "completed", true),
            ("deploy", "in_progress", false),
        ]
    );
    let ids: Vec<_> = card.checks.iter().map(|check| check.id).collect();
    assert_eq!(
        ids,
        [21, -21, -22, -23],
        "a status is not taken for the check run of the same number"
    );
}

#[test]
fn check_runs_past_the_first_page_are_read() {
    let api = Arc::new(
        at_abc()
            .on(
                "GET /repos/acme/app/commits/abc/check-runs?per_page=100",
                200,
                runs(1, 130, 120),
            )
            .on(
                "GET /repos/acme/app/commits/abc/check-runs?per_page=100&page=2",
                200,
                runs(2, 130, 120),
            )
            .on(
                "GET /repos/acme/app/commits/abc/status?per_page=100",
                200,
                json!({ "total_count": 0, "statuses": [] }),
            ),
    );
    let out = group(&api, None).call("ci_logs", &json!({ "number": 7 }), None);
    assert!(
        out.starts_with("TOOL RESULT (ci_logs):\n1 failing on #7: run 120."),
        "{out}"
    );
}

#[test]
fn checks_that_were_not_read_are_said() {
    let mut recorded = at_abc().on(
        "GET /repos/acme/app/commits/abc/status?per_page=100",
        403,
        json!({ "message": "Resource not accessible" }),
    );
    for page in 1..=5 {
        let more = if page == 1 {
            String::new()
        } else {
            format!("&page={page}")
        };
        recorded = recorded.on(
            &format!("GET /repos/acme/app/commits/abc/check-runs?per_page=100{more}"),
            200,
            runs(page, 620, 610),
        );
    }
    let out = group(&Arc::new(recorded), None).call("ci_logs", &json!({ "number": 7 }), None);
    assert!(out.contains("among the 500 that were read"), "{out}");
    assert!(
        out.contains("Only 500 of 620 check runs were read."),
        "{out}"
    );
    assert!(out.contains("Commit statuses could not be read."), "{out}");
}

/// Page `page` of `total` comments, each naming its place.
fn comments(page: usize, total: usize, size: usize) -> Value {
    ((page - 1) * 100..(page * 100).min(total))
        .map(|at| {
            json!({
                "user": { "login": "lee" }, "created_at": "2026-01-02",
                "body": format!("comment {at}. {}", "x".repeat(size))
            })
        })
        .collect()
}

fn issue_with(total: usize) -> Recorded {
    Recorded::default().on(
        "GET /repos/acme/app/issues/3",
        200,
        json!({ "title": "Login fails", "state": "open", "body": "It fails.", "html_url": "u", "comments": total }),
    )
}

#[test]
fn a_thread_over_the_cap_keeps_the_first_and_the_newest_comments() {
    let api = issue_with(90).on(
        "GET /repos/acme/app/issues/3/comments?per_page=100",
        200,
        comments(1, 90, 1000),
    );
    let out = group(&Arc::new(api), None).call("issue_read", &json!({ "number": 3 }), None);
    assert!(out.contains("It fails."), "{out}");
    assert!(out.contains("comment 0."), "{out}");
    assert!(out.contains("comment 89."), "{out}");
    assert!(!out.contains("comment 40."), "{out}");
    let shown = out.matches("comment ").count();
    assert!(
        out.contains(&format!(
            "[{} left out here, between the first and the newest]",
            90 - shown
        )),
        "{out}"
    );
    assert!(out.len() < THREAD_CAP + 200, "{}", out.len());
}

#[test]
fn a_thread_of_many_pages_reads_the_first_and_the_last() {
    let api = issue_with(730)
        .on(
            "GET /repos/acme/app/issues/3/comments?per_page=100",
            200,
            comments(1, 730, 1),
        )
        .on(
            "GET /repos/acme/app/issues/3/comments?per_page=100&page=7",
            200,
            comments(7, 730, 1),
        )
        .on(
            "GET /repos/acme/app/issues/3/comments?per_page=100&page=8",
            200,
            comments(8, 730, 1),
        );
    let out = group(&Arc::new(api), None).call("issue_read", &json!({ "number": 3 }), None);
    let at = |text: &str| {
        out.find(text)
            .unwrap_or_else(|| panic!("no {text} in {out}"))
    };
    assert!(at("comment 99.") < at("[500 left out here"), "{out}");
    assert!(at("[500 left out here") < at("comment 600."), "{out}");
    assert!(at("comment 600.") < at("comment 729."), "{out}");
}

#[test]
fn one_long_comment_or_description_hides_no_other() {
    let long = "y".repeat(40_000);
    let api = Recorded::default()
        .on(
            "GET /repos/acme/app/issues/3",
            200,
            json!({ "title": "Login fails", "state": "open", "body": long, "html_url": "u", "comments": 2 }),
        )
        .on(
            "GET /repos/acme/app/issues/3/comments?per_page=100",
            200,
            json!([
                { "user": { "login": "lee" }, "created_at": "2026-01-02", "body": format!("early {long}") },
                { "user": { "login": "sam" }, "created_at": "2026-01-03", "body": format!("late {long}") }
            ]),
        );
    let out = group(&Arc::new(api), None).call("issue_read", &json!({ "number": 3 }), None);
    assert!(out.contains("early yyy"), "{out}");
    assert!(out.contains("late yyy"), "{out}");
    assert!(out.len() < THREAD_CAP + 400, "{}", out.len());
}

/// A place of the project's own owner that the user may write to.
fn own(target: &str) -> Destination {
    Destination {
        target: target.to_owned(),
        others: false,
    }
}

/// `acme/app` as a fork of `up/lib`.
fn forked() -> Recorded {
    Recorded::default().on(
        "GET /repos/acme/app",
        200,
        json!({
            "fork": true, "default_branch": "main", "permissions": { "push": true },
            "parent": { "name": "lib", "owner": { "login": "up" }, "default_branch": "trunk" }
        }),
    )
}

#[test]
fn a_fork_opens_its_pull_request_in_the_parent() {
    let api = Arc::new(forked().on(
        "POST /repos/up/lib/pulls",
        201,
        json!({ "number": 40, "html_url": "https://github.com/up/lib/pull/40" }),
    ));
    let out = group(&api, Some("fix/login")).call(
        "pr_create",
        &json!({ "title": "Fix login" }),
        Some("github.com/up/lib"),
    );
    assert_eq!(
        out,
        "TOOL RESULT (pr_create):\nOpened pull request #40 (acme:fix/login into trunk): https://github.com/up/lib/pull/40"
    );
    let calls = api.calls.lock().unwrap();
    let sent = calls.last().unwrap().1.as_ref().unwrap();
    assert_eq!(sent["head"], "acme:fix/login");
    assert_eq!(sent["base"], "trunk");
    assert_eq!(sent.get("head_repo"), None);
}

#[test]
fn a_fork_in_the_same_organization_names_its_repository() {
    let api = Arc::new(
        Recorded::default()
            .on(
                "GET /repos/acme/app",
                200,
                json!({ "parent": {
                    "name": "lib", "owner": { "login": "Acme" }, "default_branch": "main",
                    "permissions": { "push": true }
                } }),
            )
            .on(
                "POST /repos/Acme/lib/pulls",
                201,
                json!({ "number": 41, "html_url": "u" }),
            ),
    );
    let tools = group(&api, Some("fix"));
    let args = json!({ "title": "Fix", "head": "acme:fix" });
    assert_eq!(
        tools.posts_to("pr_create", &args),
        Ok(Some(own("github.com/Acme/lib")))
    );
    tools.call("pr_create", &args, None);
    let calls = api.calls.lock().unwrap();
    let sent = calls.last().unwrap().1.as_ref().unwrap();
    assert_eq!(sent["head"], "acme:fix");
    assert_eq!(sent["head_repo"], "app");
}

#[test]
fn a_fork_reads_and_comments_in_the_parent() {
    let api = Arc::new(
        forked()
            .on(
                "GET /repos/up/lib/issues/12",
                200,
                json!({ "title": "Crash", "state": "open", "html_url": "u", "comments": 0 }),
            )
            .on(
                "GET /repos/up/lib/issues/12/comments?per_page=100",
                200,
                json!([]),
            )
            .on(
                "POST /repos/up/lib/issues/12/comments",
                201,
                json!({ "html_url": "https://github.com/up/lib/issues/12#c" }),
            )
            .on(
                "GET /repos/up/lib/pulls?state=open&head=acme:fix",
                200,
                json!([{ "number": 40 }]),
            )
            .on(
                "GET /repos/up/lib/pulls/40",
                200,
                json!({ "title": "Fix", "state": "open", "html_url": "u" }),
            ),
    );
    let tools = group(&api, Some("fix"));
    let issue = tools.call("issue_read", &json!({ "number": 12 }), None);
    assert!(issue.contains("#12 Crash"), "{issue}");
    let said = tools.call(
        "pr_comment",
        &json!({ "number": 12, "body": "Same here." }),
        Some("github.com/up/lib#12"),
    );
    assert!(said.contains("up/lib/issues/12#c"), "{said}");
    let checks = tools.call("ci_logs", &json!({}), None);
    assert!(checks.contains("No failing checks on #40"), "{checks}");
}

#[test]
fn the_question_names_the_repository_a_post_goes_to() {
    let own = Arc::new(Recorded::default());
    let fork = Arc::new(forked());
    for (api, want, others) in [
        (&own, "github.com/acme/app", false),
        (&fork, "github.com/up/lib", true),
    ] {
        let place = |target: String| Ok(Some(Destination { target, others }));
        let mut tools = group(api, Some("fix"));
        let pr = ToolGroup::destination(&mut tools, "pr_create", &json!({ "title": "Fix" }));
        assert_eq!(pr, place(want.to_owned()));
        let comment = json!({ "number": 12, "body": "Hi" });
        let said = ToolGroup::destination(&mut tools, "pr_comment", &comment);
        assert_eq!(said, place(format!("{want}#12")));
        let read = ToolGroup::destination(&mut tools, "issue_read", &json!({ "number": 12 }));
        assert_eq!(read, Ok(None));
    }
}

#[test]
fn a_repository_that_cannot_be_named_is_not_asked_about() {
    let api = Arc::new(Recorded::default().on(
        "GET /repos/acme/app",
        401,
        json!({ "message": format!("Bad credentials: {TOKEN}") }),
    ));
    let error = group(&api, Some("fix"))
        .posts_to("pr_create", &json!({ "title": "Fix" }))
        .unwrap_err();
    assert!(
        error.starts_with("TOOL ERROR (pr_create): GitHub refused the token"),
        "{error}"
    );
    assert!(!error.contains(TOKEN), "{error}");
}

#[test]
fn nothing_is_posted_to_a_place_the_user_did_not_agree_to() {
    let api = Arc::new(forked());
    let args = json!({ "title": "Fix" });
    let out = group(&api, Some("fix")).call("pr_create", &args, Some("github.com/acme/app"));
    assert!(
        out.contains("was to go to github.com/acme/app, and would now go to github.com/up/lib"),
        "{out}"
    );
    let calls = api.calls.lock().unwrap();
    assert!(calls.iter().all(|(call, _)| call.starts_with("GET ")));
}

const IN_FORK: &str =
    "This is in the fork acme/app itself. Give fork as true in later calls about it.\n";

/// `acme/app`, a fork of `up/lib`, whose branch `fix` has pull request #3 in the fork, with a failing job. Pull
/// request #3 of `up/lib` is somebody else's.
fn forked_with_its_own_pull() -> Recorded {
    let pull = |title: &str, sha: &str| {
        json!({
            "number": 3, "title": title, "state": "open", "html_url": "u", "comments": 0,
            "review_comments": 0, "head": { "sha": sha }
        })
    };
    let log = "2026-01-02T10:00:00.0000000Z ##[group]Run npm test\n\
               2026-01-02T10:00:01.0000000Z ##[error]mine is broken\n";
    let mut api = forked()
        .on(
            "GET /repos/up/lib/pulls?state=open&head=acme:fix",
            200,
            json!([]),
        )
        .on(
            "GET /repos/acme/app/pulls?state=open&head=acme:fix",
            200,
            json!([pull("Mine", "abc")]),
        )
        .on("GET /repos/acme/app/pulls/3", 200, pull("Mine", "abc"))
        .on("GET /repos/up/lib/pulls/3", 200, pull("Theirs", "def"))
        .on(
            "GET /repos/acme/app/commits/abc/check-runs?per_page=100",
            200,
            json!({ "total_count": 1, "check_runs": [{
                "id": 11, "name": "test", "status": "completed", "conclusion": "failure", "html_url": "h",
                "app": { "slug": "github-actions" }
            }] }),
        )
        .on("GET /repos/up/lib/commits/def/check-runs?per_page=100", 200, runs(1, 1, 9))
        .on_text("GET /repos/acme/app/actions/jobs/11/logs", 200, log);
    for commit in ["acme/app/commits/abc", "up/lib/commits/def"] {
        api = api.on(
            &format!("GET /repos/{commit}/status?per_page=100"),
            200,
            json!({ "total_count": 0, "statuses": [] }),
        );
    }
    for list in ["issues/3/comments", "pulls/3/comments", "pulls/3/reviews"] {
        api = api.on(
            &format!("GET /repos/acme/app/{list}?per_page=100"),
            200,
            json!([]),
        );
    }
    api
}

#[test]
fn a_pull_request_inside_the_fork_is_found_when_the_parent_has_none() {
    let api = Arc::new(forked_with_its_own_pull());
    let card = pr_card(&Shared(api.clone()), &fixed(Some("fix")), None)
        .unwrap()
        .unwrap();
    assert_eq!(
        (card.title.as_str(), card.repo.as_str()),
        ("Mine", "acme/app")
    );

    let tools = group(&api, Some("fix"));
    let read = tools.call("pr_comments", &json!({}), None);
    assert!(
        read.starts_with(&format!("TOOL RESULT (pr_comments):\n{IN_FORK}#3 Mine")),
        "{read}"
    );
    let logs = tools.call("ci_logs", &json!({}), None);
    assert!(
        logs.starts_with(&format!("TOOL RESULT (ci_logs):\n{IN_FORK}1 failing on #3")),
        "{logs}"
    );
}

#[test]
fn the_parent_is_looked_at_before_the_fork() {
    let api = Arc::new(forked_with_its_own_pull().on(
        "GET /repos/up/lib/pulls?state=open&head=acme:fix",
        200,
        json!([{ "number": 40, "title": "For them", "state": "open", "html_url": "u" }]),
    ));
    let card = pr_card(&Shared(api.clone()), &fixed(Some("fix")), None)
        .unwrap()
        .unwrap();
    assert_eq!(
        (card.title.as_str(), card.repo.as_str()),
        ("For them", "up/lib")
    );
    let calls = api.calls.lock().unwrap();
    assert!(calls.iter().all(|(call, _)| !call.contains("acme/app/")));
}

#[test]
fn the_log_of_a_card_comes_from_the_repository_of_its_pull_request() {
    let api = Arc::new(forked_with_its_own_pull());
    let report = |place: &str| ci_report(&Shared(api.clone()), &fixed(Some("fix")), place, 3);
    let mine = report("acme/app").unwrap();
    assert!(mine.starts_with(IN_FORK), "{mine}");
    assert!(mine.contains("mine is broken"), "{mine}");
    let theirs = report("up/lib").unwrap();
    assert!(theirs.starts_with("No failing checks on #3"), "{theirs}");
    let error = report("else/where").unwrap_err();
    assert!(error.contains("is in else/where"), "{error}");
}

#[test]
fn the_fork_argument_means_the_fork_itself() {
    let api = Arc::new(
        forked_with_its_own_pull()
            .on(
                "GET /repos/acme/app/issues/5",
                200,
                json!({ "title": "My list", "state": "open", "html_url": "u", "comments": 0 }),
            )
            .on(
                "GET /repos/acme/app/issues/5/comments?per_page=100",
                200,
                json!([]),
            )
            .on(
                "POST /repos/acme/app/issues/3/comments",
                201,
                json!({ "html_url": "https://github.com/acme/app/pull/3#c" }),
            )
            .on(
                "POST /repos/acme/app/pulls",
                201,
                json!({ "number": 4, "html_url": "https://github.com/acme/app/pull/4" }),
            ),
    );
    let tools = group(&api, Some("fix"));
    let pr = json!({ "title": "Fix", "fork": true });
    assert_eq!(
        tools.posts_to("pr_create", &pr),
        Ok(Some(own("github.com/acme/app")))
    );
    let made = tools.call("pr_create", &pr, Some("github.com/acme/app"));
    assert_eq!(
        made,
        format!(
            "TOOL RESULT (pr_create):\n{IN_FORK}Opened pull request #4 (fix into main): https://github.com/acme/app/pull/4"
        )
    );
    let note = json!({ "number": 3, "body": "Done.", "fork": true });
    assert_eq!(
        tools.posts_to("pr_comment", &note),
        Ok(Some(own("github.com/acme/app#3")))
    );
    let said = tools.call("pr_comment", &note, Some("github.com/acme/app#3"));
    assert!(said.contains("acme/app/pull/3#c"), "{said}");
    for (name, number, want) in [
        ("issue_read", 5, "#5 My list"),
        ("pr_comments", 3, "#3 Mine"),
        ("ci_logs", 3, "mine is broken"),
    ] {
        let text = tools.call(name, &json!({ "number": number, "fork": true }), None);
        assert!(text.contains(IN_FORK) && text.contains(want), "{text}");
    }
    let theirs = tools.call("ci_logs", &json!({ "number": 3 }), None);
    assert!(theirs.contains("No failing checks on #3"), "{theirs}");
    assert!(!theirs.contains(IN_FORK), "{theirs}");
}

#[test]
fn the_fork_argument_changes_nothing_outside_a_fork() {
    let api = Arc::new(Recorded::default());
    let place = group(&api, Some("fix"))
        .posts_to("pr_create", &json!({ "title": "Fix", "fork": true }))
        .unwrap();
    assert_eq!(place, Some(own("github.com/acme/app")));
}

#[test]
fn a_post_to_another_owner_that_nobody_agreed_to_is_refused() {
    let api = Arc::new(forked());
    let mut tools = group(&api, Some("fix"));
    let note = json!({ "number": 12, "body": "Hi" });
    for (name, args) in [
        ("pr_create", json!({ "title": "Fix" })),
        ("pr_comment", note),
    ] {
        let out = tools.call(name, &args, None);
        assert!(
            out.starts_with(&format!(
                "TOOL ERROR ({name}): This would go to github.com/up/lib"
            )),
            "{out}"
        );
        assert!(out.ends_with("Nothing was posted."), "{out}");
    }
    let agreed = json!({ "title": "Fix" });
    ToolGroup::destination(&mut tools, "pr_create", &agreed).unwrap();
    let other = tools.call("pr_create", &json!({ "title": "Another" }), None);
    assert!(other.contains("the user has not agreed to it"), "{other}");
    let calls = api.calls.lock().unwrap();
    assert!(calls.iter().all(|(call, _)| call.starts_with("GET ")));
}

/// The answer to `GET /repos/...` for a repository with these rights, or with none given.
fn rights(push: Option<bool>) -> Value {
    push.map_or_else(
        || json!({ "default_branch": "main" }),
        |push| json!({ "default_branch": "main", "permissions": { "pull": true, "push": push } }),
    )
}

/// Whether a comment is asked about in every mode, and what comes of posting it unasked. Neither may differ.
fn comment_is_asked(api: Recorded, at: &str) -> bool {
    let post = format!("POST /repos/{at}/issues/12/comments");
    let api = Arc::new(api.on(&post, 201, json!({ "html_url": "u" })));
    let tools = group(&api, Some("fix"));
    let note = json!({ "number": 12, "body": "Hi" });
    let place = tools.posts_to("pr_comment", &note).unwrap().unwrap();
    assert_eq!(place.target, format!("github.com/{at}#12"));
    let out = tools.call("pr_comment", &note, None);
    let calls = api.calls.lock().unwrap();
    let posted = calls.iter().any(|(call, _)| *call == post);
    assert_eq!(posted, !place.others, "{out}");
    assert_eq!(out.contains("may belong to someone else"), place.others);
    place.others
}

#[test]
fn a_clone_is_the_users_own_only_with_write_access() {
    for (push, asked) in [(Some(true), false), (Some(false), true), (None, true)] {
        let api = Recorded::default().on("GET /repos/acme/app", 200, rights(push));
        assert_eq!(comment_is_asked(api, "acme/app"), asked, "{push:?}");
    }
}

/// `acme/app` as a fork of `acme/lib`, whose rights GitHub gives with the fork or leaves out.
fn sibling_fork(parent: Option<bool>) -> Recorded {
    let mut lib = rights(parent);
    lib["name"] = json!("lib");
    lib["owner"] = json!({ "login": "acme" });
    let mut app = rights(Some(true));
    app["parent"] = lib;
    Recorded::default().on("GET /repos/acme/app", 200, app)
}

#[test]
fn a_parent_of_the_same_owner_is_judged_by_its_own_rights() {
    assert!(!comment_is_asked(sibling_fork(Some(true)), "acme/lib"));
    assert!(comment_is_asked(sibling_fork(Some(false)), "acme/lib"));
    // Left out with the fork, they are asked for. Without an answer the parent counts as somebody else's.
    for (push, asked) in [(Some(true), false), (Some(false), true), (None, true)] {
        let api = sibling_fork(None).on("GET /repos/acme/lib", 200, rights(push));
        assert_eq!(comment_is_asked(api, "acme/lib"), asked, "{push:?}");
    }
    assert!(comment_is_asked(sibling_fork(None), "acme/lib"));
}

#[test]
fn only_a_post_asks_for_the_rights_of_a_parent() {
    let lib = "GET /repos/acme/lib";
    let api = Arc::new(sibling_fork(None).on(lib, 200, rights(Some(true))));
    let tools = group(&api, Some("fix"));
    let asked = || {
        let calls = api.calls.lock().unwrap();
        calls.iter().filter(|(call, _)| call == lib).count()
    };
    for name in ["issue_read", "pr_comments", "ci_logs"] {
        tools.call(name, &json!({ "number": 12 }), None);
    }
    assert_eq!(asked(), 0);
    let note = json!({ "number": 12, "body": "Hi" });
    tools.posts_to("pr_comment", &note).unwrap();
    assert_eq!(asked(), 1);
}
