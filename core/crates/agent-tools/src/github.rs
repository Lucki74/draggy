//! GitHub for the model: open a pull request, comment on one, read its comments, read why CI failed and read an
//! issue, over the REST API. Posting leaves the computer, so those two tools are asked for every time but in YOLO.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use draggy_agent::agent_loop::ToolContext;
use draggy_tools::git::{GitRunner, SpawnRunner};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::runtime::Handle;

use crate::registry::{TextLookup, ToolGroup};
use crate::spec::{ToolSpec, parse_specs};
use crate::web::block_on;
use crate::workspace::{flag, text};

/// The REST API every path is relative to.
pub const API: &str = "https://api.github.com";
/// The most CI log a tool result carries, as a web fetch caps a page.
pub const LOG_CAP: usize = 24 * 1024;
/// The most a pull request or issue with its comments carries.
pub const THREAD_CAP: usize = 24 * 1024;
/// The most of one response read off the wire; a job log past this keeps its start, where the steps are named.
const BODY_LIMIT: usize = 32 * 1024 * 1024;
const FAILING_JOBS: usize = 3;

/// Where the token comes from, read at each call so signing in or out takes effect at once.
pub type TokenSource = Arc<dyn Fn() -> Option<String> + Send + Sync>;

const NO_TOKEN: &str =
    "Not signed in to GitHub. Sign in under Settings > Code > GitHub, or set GITHUB_TOKEN.";

/// What GitHub answered: the status and the body text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub body: String,
}

impl Reply {
    fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

/// One call to GitHub. A path that starts with `https://` is used as it is; any other is under [`API`].
pub trait GithubApi: Send + Sync {
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply, String>;
}

/// A token from `GITHUB_TOKEN` or `GH_TOKEN`, as the GitHub CLI reads them.
pub fn env_token() -> Option<String> {
    ["GITHUB_TOKEN", "GH_TOKEN"]
        .iter()
        .find_map(|name| std::env::var(name).ok())
        .map(|token| token.trim().to_owned())
        .filter(|token| !token.is_empty())
}

/// The repository a project pushes to and the branch it is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    pub owner: String,
    pub name: String,
    pub branch: Option<String>,
}

/// Finds the project's repository. The real one asks git; tests name one.
pub trait RepoSource: Send + Sync {
    fn repo(&self) -> Result<Repo, String>;
}

/// `owner/name` from a GitHub remote URL in any of the forms git accepts.
pub fn parse_remote(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    let rest = ["https://", "http://", "ssh://", "git://"]
        .iter()
        .find_map(|scheme| url.strip_prefix(scheme))
        .unwrap_or(url);
    let rest = match rest.split_once('@') {
        Some((user, after)) if !user.contains('/') && !user.contains(':') => after,
        _ => rest,
    };
    let path = rest
        .strip_prefix("github.com/")
        .or_else(|| rest.strip_prefix("github.com:"))?;
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        return None;
    }
    Some((owner.to_owned(), name.to_owned()))
}

/// The repository of the project folder, from `origin` and the checked-out branch.
pub struct GitRepo {
    pub root: PathBuf,
    pub runtime: Handle,
}

impl GitRepo {
    fn git(&self, args: &[&str]) -> Option<String> {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        let run = block_on(&self.runtime, SpawnRunner.run(&args, &self.root));
        (run.code == 0 && !run.missing).then(|| run.stdout.trim().to_owned())
    }
}

impl RepoSource for GitRepo {
    fn repo(&self) -> Result<Repo, String> {
        let url = self
            .git(&["remote", "get-url", "origin"])
            .ok_or("This project has no `origin` remote, so it has no GitHub repository.")?;
        let (owner, name) = parse_remote(&url)
            .ok_or("The `origin` remote of this project is not on github.com.")?;
        let branch = self
            .git(&["rev-parse", "--abbrev-ref", "HEAD"])
            .filter(|branch| !branch.is_empty() && branch != "HEAD");
        Ok(Repo {
            owner,
            name,
            branch,
        })
    }
}

/// The real API over HTTPS, with the token from `token`.
pub struct HttpApi {
    runtime: Handle,
    token: TokenSource,
    client: reqwest::Client,
}

impl HttpApi {
    pub fn new(runtime: Handle, token: TokenSource) -> Self {
        Self {
            runtime,
            token,
            client: draggy_web::tls::client(),
        }
    }

    /// For the sign-in calls, which carry no token yet.
    pub fn anonymous(runtime: Handle) -> Self {
        Self::new(runtime, Arc::new(|| None))
    }
}

impl GithubApi for HttpApi {
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply, String> {
        let signin = path.starts_with("https://github.com/login/");
        let token = (self.token)();
        if token.is_none() && !signin {
            return Err(NO_TOKEN.to_owned());
        }
        let url = if path.starts_with("https://") {
            path.to_owned()
        } else {
            format!("{API}{path}")
        };
        let mut request = if method == "POST" {
            self.client.post(&url)
        } else {
            self.client.get(&url)
        };
        request = request
            .timeout(Duration::from_secs(60))
            .header("User-Agent", "Draggy")
            .header(
                "Accept",
                if signin {
                    "application/json"
                } else {
                    "application/vnd.github+json"
                },
            )
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(token) = token.filter(|_| !signin) {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        if let Some(body) = body {
            request = request
                .header("Content-Type", "application/json")
                .body(body.to_string());
        }
        block_on(&self.runtime, async move {
            let mut response = request
                .send()
                .await
                .map_err(|error| format!("GitHub could not be reached: {}", error.without_url()))?;
            let status = response.status().as_u16();
            let mut bytes = Vec::new();
            while let Some(chunk) = response
                .chunk()
                .await
                .map_err(|error| format!("GitHub stopped answering: {}", error.without_url()))?
            {
                bytes.extend_from_slice(&chunk);
                if bytes.len() >= BODY_LIMIT {
                    break;
                }
            }
            Ok(Reply {
                status,
                body: String::from_utf8_lossy(&bytes).into_owned(),
            })
        })
    }
}

/// Why a call failed, in GitHub's words where it gave some. Never the token, never a header.
fn api_error(reply: &Reply) -> String {
    let value = reply.json();
    let message = value
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let details: Vec<&str> = value
        .get("errors")
        .and_then(Value::as_array)
        .map(|errors| {
            errors
                .iter()
                .filter_map(|error| error.get("message").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    let said = [message]
        .into_iter()
        .chain(details)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let lead = match reply.status {
        401 => "GitHub refused the token. Sign in to GitHub again in Settings.".to_owned(),
        403 => "GitHub refused this: the token lacks the permission, or the rate limit is reached."
            .to_owned(),
        404 => "GitHub found nothing there, or the token cannot see this repository.".to_owned(),
        status => format!("GitHub answered {status}."),
    };
    if said.is_empty() {
        lead
    } else {
        format!("{lead} {said}")
    }
}

fn get(api: &dyn GithubApi, path: &str) -> Result<Value, String> {
    let reply = api.call("GET", path, None)?;
    if reply.ok() {
        Ok(reply.json())
    } else {
        Err(api_error(&reply))
    }
}

fn post(api: &dyn GithubApi, path: &str, body: &Value) -> Result<Value, String> {
    let reply = api.call("POST", path, Some(body))?;
    if reply.ok() {
        Ok(reply.json())
    } else {
        Err(api_error(&reply))
    }
}

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn number_of(args: &Value) -> Option<u64> {
    match args.get("number") {
        Some(Value::Number(number)) => number
            .as_u64()
            .or_else(|| number.as_f64().map(|n| n as u64)),
        Some(Value::String(text)) => text.trim().trim_start_matches('#').parse().ok(),
        _ => None,
    }
    .filter(|number| *number > 0)
}

fn base(repo: &Repo) -> String {
    format!("/repos/{}/{}", repo.owner, repo.name)
}

/// The open pull request of the current branch.
pub fn branch_pr(api: &dyn GithubApi, repo: &Repo) -> Result<Option<u64>, String> {
    let Some(branch) = &repo.branch else {
        return Ok(None);
    };
    let found = get(
        api,
        &format!(
            "{}/pulls?state=open&head={}:{}",
            base(repo),
            repo.owner,
            branch
        ),
    )?;
    Ok(found
        .as_array()
        .and_then(|list| list.first())
        .and_then(|pr| pr.get("number"))
        .and_then(Value::as_u64))
}

fn pr_number(api: &dyn GithubApi, repo: &Repo, args: &Value) -> Result<u64, String> {
    if let Some(number) = number_of(args) {
        return Ok(number);
    }
    match (&repo.branch, branch_pr(api, repo)?) {
        (_, Some(number)) => Ok(number),
        (Some(branch), None) => Err(format!(
            "Branch {branch} has no open pull request. Give the pull request number."
        )),
        (None, None) => Err("Not on a branch. Give the pull request number.".to_owned()),
    }
}

/// Cuts text to `cap` bytes on a character boundary, saying so.
fn cap_text(text: &str, cap: usize) -> String {
    if text.len() <= cap {
        return text.to_owned();
    }
    let mut end = cap;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n[cut: {} more bytes not shown]",
        &text[..end],
        text.len() - end
    )
}

/// Drops the timestamp GitHub puts at the start of each log line.
fn untimed(line: &str) -> &str {
    let line = line.strip_prefix('\u{feff}').unwrap_or(line);
    match line.split_once(' ') {
        Some((stamp, rest))
            if stamp.len() >= 20
                && stamp.ends_with('Z')
                && stamp.as_bytes()[0].is_ascii_digit()
                && stamp.contains('T') =>
        {
            rest
        }
        _ => line,
    }
}

/// A job log cut to its failing steps: each step starts at a `##[group]Run` line, and a failing one holds an
/// `##[error]` line. With no marked error the last step stands in. Each step keeps its end, where the error is.
pub fn trim_log(log: &str, cap: usize) -> String {
    let mut steps: Vec<Vec<&str>> = vec![Vec::new()];
    for line in log.lines().map(untimed) {
        if line.starts_with("##[group]Run ") || line.starts_with("Post job cleanup.") {
            steps.push(Vec::new());
        }
        if let Some(step) = steps.last_mut() {
            step.push(line);
        }
    }
    steps.retain(|step| !step.is_empty());
    let mut failing: Vec<&Vec<&str>> = steps
        .iter()
        .filter(|step| step.iter().any(|line| line.starts_with("##[error]")))
        .collect();
    if failing.is_empty() {
        failing.extend(steps.last());
    }
    let share = cap / failing.len().max(1);
    failing
        .iter()
        .map(|step| {
            let title = step[0]
                .strip_prefix("##[group]")
                .unwrap_or(step[0])
                .to_owned();
            let body: Vec<&str> = step[1..]
                .iter()
                .filter(|line| !line.starts_with("##[endgroup]"))
                .copied()
                .collect();
            let mut kept: Vec<&str> = Vec::new();
            let mut size = title.len();
            for line in body.iter().rev() {
                if size + line.len() + 1 > share {
                    break;
                }
                size += line.len() + 1;
                kept.push(line);
            }
            kept.reverse();
            let cut = body.len() - kept.len();
            let note = if cut > 0 {
                format!("\n[{cut} earlier lines of this step cut]")
            } else {
                String::new()
            };
            format!("Step: {title}{note}\n{}", kept.join("\n"))
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// One check run, as the PR card shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub id: u64,
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub url: String,
    pub actions: bool,
}

impl Check {
    pub fn failed(&self) -> bool {
        matches!(
            self.conclusion.as_deref(),
            Some("failure" | "timed_out" | "startup_failure" | "action_required")
        )
    }
}

/// A pull request with its checks, for the PR card in Code mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrCard {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: String,
    pub draft: bool,
    pub checks: Vec<Check>,
}

fn checks_of(api: &dyn GithubApi, repo: &Repo, sha: &str) -> Result<Vec<Check>, String> {
    let runs = get(
        api,
        &format!("{}/commits/{sha}/check-runs?per_page=100", base(repo)),
    )?;
    Ok(runs
        .get("check_runs")
        .and_then(Value::as_array)
        .map(|runs| {
            runs.iter()
                .map(|run| Check {
                    id: run.get("id").and_then(Value::as_u64).unwrap_or_default(),
                    name: str_of(run, "name").to_owned(),
                    status: str_of(run, "status").to_owned(),
                    conclusion: run
                        .get("conclusion")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    url: str_of(run, "html_url").to_owned(),
                    actions: run
                        .get("app")
                        .map(|app| str_of(app, "slug") == "github-actions")
                        .unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default())
}

/// The card for a pull request, or for the open one of the current branch. `None` when the branch has none.
pub fn pr_card(
    api: &dyn GithubApi,
    repo: &Repo,
    number: Option<u64>,
) -> Result<Option<PrCard>, String> {
    let number = match number {
        Some(number) => number,
        None => match branch_pr(api, repo)? {
            Some(number) => number,
            None => return Ok(None),
        },
    };
    let pr = get(api, &format!("{}/pulls/{number}", base(repo)))?;
    let sha = pr
        .get("head")
        .map(|head| str_of(head, "sha"))
        .unwrap_or_default();
    let merged = pr.get("merged").and_then(Value::as_bool).unwrap_or(false);
    Ok(Some(PrCard {
        number,
        title: str_of(&pr, "title").to_owned(),
        url: str_of(&pr, "html_url").to_owned(),
        state: if merged {
            "merged".to_owned()
        } else {
            str_of(&pr, "state").to_owned()
        },
        draft: pr.get("draft").and_then(Value::as_bool).unwrap_or(false),
        checks: if sha.is_empty() {
            Vec::new()
        } else {
            checks_of(api, repo, sha)?
        },
    }))
}

/// The failing checks of a pull request and the failing step of each Actions job, cut to [`LOG_CAP`].
pub fn ci_report(api: &dyn GithubApi, repo: &Repo, number: u64) -> Result<String, String> {
    let Some(card) = pr_card(api, repo, Some(number))? else {
        return Err(format!("Pull request #{number} was not found."));
    };
    let failing: Vec<&Check> = card.checks.iter().filter(|check| check.failed()).collect();
    if failing.is_empty() {
        let pending = card
            .checks
            .iter()
            .filter(|check| check.status != "completed")
            .count();
        return Ok(format!(
            "No failing checks on #{number}: {} checks, {pending} still running.",
            card.checks.len()
        ));
    }
    let names: Vec<&str> = failing.iter().map(|check| check.name.as_str()).collect();
    let mut parts = vec![format!(
        "{} failing on #{number}: {}.",
        failing.len(),
        names.join(", ")
    )];
    let jobs: Vec<&&Check> = failing
        .iter()
        .filter(|check| check.actions)
        .take(FAILING_JOBS)
        .collect();
    let share = LOG_CAP / jobs.len().max(1);
    for check in failing.iter().filter(|check| !check.actions) {
        parts.push(format!(
            "{} is not a GitHub Actions job; its log is at {}",
            check.name, check.url
        ));
    }
    for check in jobs {
        let reply = api.call(
            "GET",
            &format!("{}/actions/jobs/{}/logs", base(repo), check.id),
            None,
        )?;
        if reply.ok() {
            parts.push(format!(
                "== {} ==\n{}",
                check.name,
                trim_log(&reply.body, share)
            ));
        } else {
            parts.push(format!(
                "== {} ==\nThe log could not be read. {}",
                check.name,
                api_error(&reply)
            ));
        }
    }
    Ok(parts.join("\n\n"))
}

fn comments_text(list: &Value, review: bool) -> Vec<String> {
    list.as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    let who = item
                        .get("user")
                        .map(|user| str_of(user, "login"))
                        .unwrap_or_default();
                    let place = if review {
                        let line = item
                            .get("line")
                            .and_then(Value::as_u64)
                            .map(|line| format!(":{line}"))
                            .unwrap_or_default();
                        format!(" on {}{line}", str_of(item, "path"))
                    } else {
                        String::new()
                    };
                    format!(
                        "- {who}{place} ({}):\n{}",
                        str_of(item, "created_at"),
                        str_of(item, "body").trim()
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn describe_pr(api: &dyn GithubApi, repo: &Repo, number: u64) -> Result<String, String> {
    let root = base(repo);
    let pr = get(api, &format!("{root}/pulls/{number}"))?;
    let comments = get(
        api,
        &format!("{root}/issues/{number}/comments?per_page=100"),
    )?;
    let reviews = get(api, &format!("{root}/pulls/{number}/comments?per_page=100"))?;
    let merged = pr.get("merged").and_then(Value::as_bool).unwrap_or(false);
    let state = if merged {
        "merged"
    } else {
        str_of(&pr, "state")
    };
    let from = pr.get("head").map(|h| str_of(h, "ref")).unwrap_or_default();
    let into = pr.get("base").map(|b| str_of(b, "ref")).unwrap_or_default();
    let author = pr
        .get("user")
        .map(|u| str_of(u, "login"))
        .unwrap_or_default();
    let mut text = format!(
        "#{number} {} ({state}, {from} into {into}, by {author})\n{}\n\n{}",
        str_of(&pr, "title"),
        str_of(&pr, "html_url"),
        str_of(&pr, "body").trim()
    );
    let said = comments_text(&comments, false);
    let reviewed = comments_text(&reviews, true);
    if said.is_empty() && reviewed.is_empty() {
        text.push_str("\n\nNo comments.");
    }
    if !said.is_empty() {
        text.push_str(&format!("\n\nComments:\n{}", said.join("\n")));
    }
    if !reviewed.is_empty() {
        text.push_str(&format!("\n\nReview comments:\n{}", reviewed.join("\n")));
    }
    Ok(cap_text(&text, THREAD_CAP))
}

fn describe_issue(api: &dyn GithubApi, repo: &Repo, number: u64) -> Result<String, String> {
    let root = base(repo);
    let issue = get(api, &format!("{root}/issues/{number}"))?;
    let comments = get(
        api,
        &format!("{root}/issues/{number}/comments?per_page=100"),
    )?;
    let author = issue
        .get("user")
        .map(|u| str_of(u, "login"))
        .unwrap_or_default();
    let labels: Vec<&str> = issue
        .get("labels")
        .and_then(Value::as_array)
        .map(|labels| labels.iter().map(|label| str_of(label, "name")).collect())
        .unwrap_or_default();
    let labels = if labels.is_empty() {
        String::new()
    } else {
        format!(", labels: {}", labels.join(", "))
    };
    let kind = if issue.get("pull_request").is_some() {
        "pull request"
    } else {
        "issue"
    };
    let mut text = format!(
        "#{number} {} ({kind}, {}, by {author}{labels})\n{}\n\n{}",
        str_of(&issue, "title"),
        str_of(&issue, "state"),
        str_of(&issue, "html_url"),
        str_of(&issue, "body").trim()
    );
    let said = comments_text(&comments, false);
    if said.is_empty() {
        text.push_str("\n\nNo comments.");
    } else {
        text.push_str(&format!("\n\nComments:\n{}", said.join("\n")));
    }
    Ok(cap_text(&text, THREAD_CAP))
}

fn create_pr(api: &dyn GithubApi, repo: &Repo, args: &Value) -> Result<String, String> {
    let head = match text(args, "head").trim() {
        "" => repo
            .branch
            .clone()
            .ok_or("Not on a branch. Give the branch to merge as head.")?,
        head => head.to_owned(),
    };
    let target = match text(args, "base").trim() {
        "" => {
            let found = get(api, &base(repo))?;
            match str_of(&found, "default_branch") {
                "" => return Err("GitHub did not name the default branch. Give base.".to_owned()),
                branch => branch.to_owned(),
            }
        }
        target => target.to_owned(),
    };
    let body = json!({
        "title": text(args, "title").trim(),
        "body": text(args, "body"),
        "head": head,
        "base": target,
        "draft": flag(args, "draft"),
    });
    let reply = api.call("POST", &format!("{}/pulls", base(repo)), Some(&body))?;
    if !reply.ok() {
        let error = api_error(&reply);
        return Err(if reply.status == 422 && error.contains("head") {
            format!("{error} Push branch {head} first.")
        } else {
            error
        });
    }
    let made = reply.json();
    Ok(format!(
        "Opened pull request #{} ({head} into {target}): {}",
        made.get("number")
            .and_then(Value::as_u64)
            .unwrap_or_default(),
        str_of(&made, "html_url")
    ))
}

fn comment(api: &dyn GithubApi, repo: &Repo, args: &Value) -> Result<String, String> {
    let number = number_of(args).ok_or("Give the pull request or issue number.")?;
    let body = text(args, "body").trim();
    if body.is_empty() {
        return Err("The comment is empty.".to_owned());
    }
    let made = post(
        api,
        &format!("{}/issues/{number}/comments", base(repo)),
        &json!({ "body": body }),
    )?;
    Ok(format!(
        "Posted a comment on #{number}: {}",
        str_of(&made, "html_url")
    ))
}

/// A code the user types on github.com/login/device to let Draggy act for them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval: u64,
    pub expires_in: u64,
}

/// Where a device sign-in stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevicePoll {
    Pending,
    SlowDown,
    Token(String),
    Failed(String),
}

/// Starts the device flow for an OAuth app.
pub fn device_start(api: &dyn GithubApi, client_id: &str) -> Result<DeviceCode, String> {
    let found = post(
        api,
        "https://github.com/login/device/code",
        &json!({ "client_id": client_id, "scope": "repo" }),
    )?;
    let code = DeviceCode {
        device_code: str_of(&found, "device_code").to_owned(),
        user_code: str_of(&found, "user_code").to_owned(),
        verification_uri: str_of(&found, "verification_uri").to_owned(),
        interval: found.get("interval").and_then(Value::as_u64).unwrap_or(5),
        expires_in: found
            .get("expires_in")
            .and_then(Value::as_u64)
            .unwrap_or(900),
    };
    if code.device_code.is_empty() || code.user_code.is_empty() {
        return Err(match str_of(&found, "error_description") {
            "" => "GitHub did not start the sign-in.".to_owned(),
            said => said.to_owned(),
        });
    }
    Ok(code)
}

/// Asks once whether the user has entered the code.
pub fn device_poll(api: &dyn GithubApi, client_id: &str, device_code: &str) -> DevicePoll {
    let found = match post(
        api,
        "https://github.com/login/oauth/access_token",
        &json!({
            "client_id": client_id,
            "device_code": device_code,
            "grant_type": "urn:ietf:params:oauth:grant-type:device_code",
        }),
    ) {
        Ok(found) => found,
        Err(error) => return DevicePoll::Failed(error),
    };
    match (str_of(&found, "access_token"), str_of(&found, "error")) {
        (token, _) if !token.is_empty() => DevicePoll::Token(token.to_owned()),
        (_, "authorization_pending") => DevicePoll::Pending,
        (_, "slow_down") => DevicePoll::SlowDown,
        (_, "expired_token") => DevicePoll::Failed("The code expired. Start again.".to_owned()),
        (_, "access_denied") => DevicePoll::Failed("The sign-in was declined.".to_owned()),
        (_, error) => DevicePoll::Failed(match str_of(&found, "error_description") {
            "" if error.is_empty() => "GitHub did not finish the sign-in.".to_owned(),
            "" => error.to_owned(),
            said => said.to_owned(),
        }),
    }
}

/// The login a token belongs to; checks a pasted token before it is kept.
pub fn whoami(api: &dyn GithubApi) -> Result<String, String> {
    let user = get(api, "/user")?;
    match str_of(&user, "login") {
        "" => Err("GitHub did not say who this token belongs to.".to_owned()),
        login => Ok(login.to_owned()),
    }
}

/// Takes every copy of the token out of a text.
pub fn redact(text: &str, token: Option<&str>) -> String {
    match token.filter(|token| token.len() >= 8) {
        Some(token) => text.replace(token, "[token]"),
        None => text.to_owned(),
    }
}

pub struct GithubGroup {
    specs: Vec<ToolSpec>,
    api: Arc<dyn GithubApi>,
    repo: Arc<dyn RepoSource>,
    token: TokenSource,
}

impl GithubGroup {
    pub fn new(api: Arc<dyn GithubApi>, repo: Arc<dyn RepoSource>, token: TokenSource) -> Self {
        Self {
            specs: parse_specs(include_str!("../../../../shared/tools/github.json")),
            api,
            repo,
            token,
        }
    }

    /// The real API for a project folder.
    pub fn for_project(root: PathBuf, runtime: Handle, token: TokenSource) -> Self {
        Self::new(
            Arc::new(HttpApi::new(runtime.clone(), token.clone())),
            Arc::new(GitRepo { root, runtime }),
            token,
        )
    }

    /// Runs one tool and gives its result text, as the TS loop asks for it over IPC.
    pub fn call(&self, name: &str, args: &Value) -> String {
        let api = self.api.as_ref();
        let result = self.repo.repo().and_then(|repo| match name {
            "pr_create" => create_pr(api, &repo, args),
            "pr_comment" => comment(api, &repo, args),
            "pr_comments" => pr_number(api, &repo, args).and_then(|n| describe_pr(api, &repo, n)),
            "ci_logs" => pr_number(api, &repo, args).and_then(|n| ci_report(api, &repo, n)),
            "issue_read" => number_of(args)
                .ok_or_else(|| "Give the issue number.".to_owned())
                .and_then(|n| describe_issue(api, &repo, n)),
            other => Err(format!("Unknown tool {other}.")),
        });
        let text = match result {
            Ok(text) => format!("TOOL RESULT ({name}):\n{text}"),
            Err(error) => format!("TOOL ERROR ({name}): {error}"),
        };
        redact(&text, (self.token)().as_deref())
    }
}

impl ToolGroup for GithubGroup {
    fn group(&self) -> &'static str {
        "github"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(
        &mut self,
        name: &str,
        args: &Value,
        _ctx: &mut ToolContext<'_>,
        _text: &dyn TextLookup,
    ) -> String {
        self.call(name, args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_in_every_form() {
        let want = Some(("acme".to_owned(), "app".to_owned()));
        for url in [
            "https://github.com/acme/app.git",
            "https://github.com/acme/app",
            "https://user@github.com/acme/app.git",
            "git@github.com:acme/app.git",
            "ssh://git@github.com/acme/app.git",
            "git://github.com/acme/app/",
        ] {
            assert_eq!(parse_remote(url), want, "{url}");
        }
        assert_eq!(parse_remote("https://gitlab.com/acme/app.git"), None);
        assert_eq!(parse_remote("https://github.com/acme"), None);
    }

    #[test]
    fn timestamps_go_and_the_failing_step_stays() {
        let log = "2024-05-01T10:00:00.1234567Z ##[group]Run actions/checkout@v4\n\
                   2024-05-01T10:00:01.0000000Z checked out\n\
                   2024-05-01T10:00:02.0000000Z ##[group]Run npm test\n\
                   2024-05-01T10:00:03.0000000Z FAIL src/a.test.ts\n\
                   2024-05-01T10:00:04.0000000Z ##[error]Process completed with exit code 1.\n\
                   2024-05-01T10:00:05.0000000Z Post job cleanup.\n\
                   2024-05-01T10:00:06.0000000Z done\n";
        let trimmed = trim_log(log, LOG_CAP);
        assert!(trimmed.starts_with("Step: Run npm test"), "{trimmed}");
        assert!(trimmed.contains("FAIL src/a.test.ts"));
        assert!(!trimmed.contains("checked out"));
        assert!(!trimmed.contains("2024-05-01T"));
    }

    #[test]
    fn a_long_step_keeps_its_end_under_the_cap() {
        let mut log = String::from("##[group]Run cargo test\n");
        for i in 0..5000 {
            log.push_str(&format!("line {i} of noise\n"));
        }
        log.push_str("##[error]the real failure\n");
        let trimmed = trim_log(&log, 2048);
        assert!(trimmed.len() < 2300, "{}", trimmed.len());
        assert!(trimmed.contains("the real failure"));
        assert!(trimmed.contains("earlier lines of this step cut"));
    }

    #[test]
    fn redaction_removes_the_token() {
        assert_eq!(
            redact("Bearer ghp_secret123 seen", Some("ghp_secret123")),
            "Bearer [token] seen"
        );
    }
}
