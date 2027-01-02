//! GitHub for the model: open a pull request, comment on one, read its comments, read why CI failed and read an
//! issue, over the REST API. Posting leaves the computer, so those two tools are asked for every time. YOLO skips the
//! question only for a repository of the project's own owner that the user may write to.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use draggy_agent::agent_loop::{Destination, ToolContext};
use draggy_js::encode_uri_component;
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
/// About the most a pull request or issue with its comments carries.
pub const THREAD_CAP: usize = 24 * 1024;
/// The most of one response read off the wire; a job log past this keeps its start, where the steps are named.
const BODY_LIMIT: usize = 32 * 1024 * 1024;
const FAILING_JOBS: usize = 3;
/// The most failing checks a result names.
const NAMED_CHECKS: usize = 30;
/// How many things a page of a GitHub list holds.
const PAGE: usize = 100;
/// The most pages of reviews read for one pull request; GitHub gives them oldest first and does not count them.
const REVIEW_PAGES: usize = 10;
/// The most pages of check runs, and of commit statuses, read for one commit.
const CHECK_PAGES: usize = 5;

/// Where the token comes from, read at each call so signing in or out takes effect at once.
pub type TokenSource = Arc<dyn Fn() -> Option<String> + Send + Sync>;

const NO_TOKEN: &str = "Not signed in to GitHub. Add the GitHub extension, or set GITHUB_TOKEN.";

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
        401 => "GitHub refused the token. Update it in the GitHub extension.".to_owned(),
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

/// The address of one page of a list. The first page is the bare list.
fn paged(path: &str, page: usize) -> String {
    match page {
        1 => format!("{path}?per_page={PAGE}"),
        page => format!("{path}?per_page={PAGE}&page={page}"),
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

/// A project's own repository, when it is a fork.
#[derive(Clone)]
struct Fork {
    repo: Repo,
    default_branch: String,
    may_push: Option<bool>,
}

/// Where a project's pull requests and issues are: its own repository or, for a fork, the one it was forked from.
#[derive(Clone)]
struct Home {
    repo: Repo,
    /// Set while `repo` is the one the project was forked from.
    fork: Option<Fork>,
    default_branch: String,
    /// Whether `repo` is a fork itself, chosen over the one it was forked from.
    inside_fork: bool,
    /// Whether the signed-in user may write to `repo`. None when GitHub did not say.
    may_push: Option<bool>,
}

impl Home {
    /// The owner of the branches the project pushes.
    fn pusher(&self) -> &str {
        &self
            .fork
            .as_ref()
            .map_or(&self.repo, |fork| &fork.repo)
            .owner
    }

    /// The fork itself, for people who keep one as a project of its own. None when the project is no fork.
    fn inside_fork(&self) -> Option<Home> {
        self.fork.clone().map(|fork| Home {
            repo: fork.repo,
            fork: None,
            default_branch: fork.default_branch,
            inside_fork: true,
            may_push: fork.may_push,
        })
    }

    /// The repository a call means: its `fork` argument picks the fork itself.
    fn meant(self, args: &Value) -> Home {
        match self.inside_fork() {
            Some(fork) if flag(args, "fork") => fork,
            _ => self,
        }
    }

    /// Whether posts go to a repository that may belong to someone else: another owner than the project's own, or one
    /// GitHub does not say the user may write to. Only a parent whose rights were left out costs a request.
    fn others(&self, api: &dyn GithubApi) -> bool {
        if !self.pusher().eq_ignore_ascii_case(&self.repo.owner) {
            return true;
        }
        let may_push = match (self.may_push, &self.fork) {
            (None, Some(_)) => get(api, &base(&self.repo)).ok().as_ref().and_then(may_push),
            (known, _) => known,
        };
        may_push != Some(true)
    }

    /// `owner/name`, as GitHub writes it.
    fn full_name(&self) -> String {
        format!("{}/{}", self.repo.owner, self.repo.name)
    }

    /// A result for the model. The same number is another pull request in the parent, so one in the fork says so.
    fn noted(&self, text: String) -> String {
        if self.inside_fork {
            format!(
                "This is in the fork {} itself. Give fork as true in later calls about it.\n{text}",
                self.full_name()
            )
        } else {
            text
        }
    }
}

/// Whether the signed-in user may write to a repository, as GitHub's answer about it says. None when it does not say.
fn may_push(repository: &Value) -> Option<bool> {
    repository.pointer("/permissions/push")?.as_bool()
}

fn home(api: &dyn GithubApi, repo: &Repo) -> Result<Home, String> {
    let found = get(api, &base(repo))?;
    let default_branch = str_of(&found, "default_branch").to_owned();
    let parent = found.get("parent").and_then(|parent| {
        let owner = parent.get("owner").map(|owner| str_of(owner, "login"))?;
        let name = str_of(parent, "name");
        (!owner.is_empty() && !name.is_empty()).then(|| Home {
            repo: Repo {
                owner: owner.to_owned(),
                name: name.to_owned(),
                branch: repo.branch.clone(),
            },
            fork: Some(Fork {
                repo: repo.clone(),
                default_branch: default_branch.clone(),
                may_push: may_push(&found),
            }),
            default_branch: str_of(parent, "default_branch").to_owned(),
            inside_fork: false,
            may_push: may_push(parent),
        })
    });
    Ok(parent.unwrap_or_else(|| Home {
        repo: repo.clone(),
        fork: None,
        default_branch,
        inside_fork: false,
        may_push: may_push(&found),
    }))
}

/// The open pull request of the current branch, with its number.
fn branch_pr(api: &dyn GithubApi, home: &Home) -> Result<Option<(u64, Value)>, String> {
    let repo = &home.repo;
    let Some(branch) = &repo.branch else {
        return Ok(None);
    };
    let mut found = get(
        api,
        &format!(
            "{}/pulls?state=open&head={}:{}",
            base(repo),
            home.pusher(),
            encode_uri_component(branch)
        ),
    )?;
    Ok(found
        .get_mut(0)
        .map(Value::take)
        .and_then(|pr| Some((pr.get("number")?.as_u64()?, pr))))
}

/// The open pull request of the current branch and the repository it is in: the parent of a fork first, then the fork.
fn find_branch_pr(api: &dyn GithubApi, home: Home) -> Result<Option<(Home, u64, Value)>, String> {
    if let Some((number, pr)) = branch_pr(api, &home)? {
        return Ok(Some((home, number, pr)));
    }
    let Some(fork) = home.inside_fork() else {
        return Ok(None);
    };
    Ok(branch_pr(api, &fork)?.map(|(number, pr)| (fork, number, pr)))
}

/// The pull request a call is about, and the repository it is in.
fn pr_of(api: &dyn GithubApi, home: Home, args: &Value) -> Result<(Home, u64), String> {
    if let Some(number) = number_of(args) {
        return Ok((home, number));
    }
    let branch = home.repo.branch.clone();
    match (branch, find_branch_pr(api, home)?) {
        (_, Some((home, number, _))) => Ok((home, number)),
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

/// One check run or commit status, as the PR card shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    /// The number of a check run, or that of a commit status below zero, since GitHub counts the two apart.
    pub id: i64,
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
    /// `owner/name` of the repository it is in.
    pub repo: String,
    pub state: String,
    pub draft: bool,
    pub checks: Vec<Check>,
    /// What is missing from `checks`, for the model. The card says only that something is.
    pub unread: Option<String>,
}

/// What reports on a commit, and what of it could not be read.
struct Checks {
    list: Vec<Check>,
    unread: Option<String>,
}

/// One kind of report on a commit, page by page up to [`CHECK_PAGES`], with how many GitHub says there are.
fn reports(api: &dyn GithubApi, path: &str, key: &str) -> Result<(Vec<Value>, usize), String> {
    let mut found = Vec::new();
    let mut total = 0;
    for page in 1..=CHECK_PAGES {
        let mut answer = get(api, &paged(path, page))?;
        total = answer
            .get("total_count")
            .and_then(Value::as_u64)
            .map_or(0, |count| count as usize);
        let Some(Value::Array(items)) = answer.get_mut(key).map(Value::take) else {
            break;
        };
        let full = items.len() >= PAGE;
        found.extend(items);
        if !full || found.len() >= total {
            break;
        }
    }
    let total = total.max(found.len());
    Ok((found, total))
}

/// The check runs of a commit and its statuses, which many services still report through.
fn checks_of(api: &dyn GithubApi, repo: &Repo, sha: &str) -> Result<Checks, String> {
    let commit = format!("{}/commits/{sha}", base(repo));
    let mut unread = Vec::new();
    let mut cut = |read: usize, total: usize, what: &str| {
        if read < total {
            unread.push(format!("Only {read} of {total} {what} were read."));
        }
    };
    let (runs, total) = reports(api, &format!("{commit}/check-runs"), "check_runs")?;
    cut(runs.len(), total, "check runs");
    let mut list: Vec<Check> = runs
        .iter()
        .map(|run| Check {
            id: run.get("id").and_then(Value::as_i64).unwrap_or_default(),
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
        .collect();
    // A token may read check runs and not statuses.
    match reports(api, &format!("{commit}/status"), "statuses") {
        Ok((statuses, total)) => {
            cut(statuses.len(), total, "commit statuses");
            list.extend(
                statuses
                    .iter()
                    .map(|status| status_check(repo, sha, status)),
            );
        }
        Err(error) => unread.push(format!("Commit statuses could not be read. {error}")),
    }
    Ok(Checks {
        list,
        unread: (!unread.is_empty()).then(|| unread.join(" ")),
    })
}

/// A commit status in the shape of a check run.
fn status_check(repo: &Repo, sha: &str, status: &Value) -> Check {
    let conclusion = match str_of(status, "state") {
        "pending" => None,
        "success" => Some("success"),
        _ => Some("failure"),
    };
    Check {
        id: -status.get("id").and_then(Value::as_i64).unwrap_or_default(),
        name: str_of(status, "context").to_owned(),
        status: match conclusion {
            Some(_) => "completed",
            None => "in_progress",
        }
        .to_owned(),
        conclusion: conclusion.map(str::to_owned),
        url: match str_of(status, "target_url") {
            "" => format!(
                "https://github.com/{}/{}/commit/{sha}",
                repo.owner, repo.name
            ),
            url => url.to_owned(),
        },
        actions: false,
    }
}

/// The card for a pull request, or for the open one of the current branch. `None` when the branch has none.
pub fn pr_card(
    api: &dyn GithubApi,
    repo: &Repo,
    number: Option<u64>,
) -> Result<Option<PrCard>, String> {
    let home = home(api, repo)?;
    if let Some(number) = number {
        return numbered_card(api, &home, number).map(Some);
    }
    find_branch_pr(api, home)?
        .map(|(home, number, pr)| card_of(api, &home, number, &pr))
        .transpose()
}

fn numbered_card(api: &dyn GithubApi, home: &Home, number: u64) -> Result<PrCard, String> {
    let pr = get(api, &format!("{}/pulls/{number}", base(&home.repo)))?;
    card_of(api, home, number, &pr)
}

fn card_of(api: &dyn GithubApi, home: &Home, number: u64, pr: &Value) -> Result<PrCard, String> {
    let repo = &home.repo;
    let sha = pr
        .get("head")
        .map(|head| str_of(head, "sha"))
        .unwrap_or_default();
    let merged = pr.get("merged").and_then(Value::as_bool).unwrap_or(false);
    let checks = if sha.is_empty() {
        Checks {
            list: Vec::new(),
            unread: None,
        }
    } else {
        checks_of(api, repo, sha)?
    };
    Ok(PrCard {
        number,
        title: str_of(pr, "title").to_owned(),
        url: str_of(pr, "html_url").to_owned(),
        repo: home.full_name(),
        state: if merged {
            "merged".to_owned()
        } else {
            str_of(pr, "state").to_owned()
        },
        draft: pr.get("draft").and_then(Value::as_bool).unwrap_or(false),
        checks: checks.list,
        unread: checks.unread,
    })
}

/// The failing checks of a pull request and the failing step of each Actions job, cut to [`LOG_CAP`]. `place` is the
/// repository its card named. It has to be the project's own or the one that was forked from.
pub fn ci_report(
    api: &dyn GithubApi,
    repo: &Repo,
    place: &str,
    number: u64,
) -> Result<String, String> {
    let home = home(api, repo)?;
    let fork = home.inside_fork();
    let home = [Some(home), fork]
        .into_iter()
        .flatten()
        .find(|home| home.full_name() == place)
        .ok_or_else(|| {
            format!(
                "Pull request #{number} is in {place}, which this project no longer belongs to."
            )
        })?;
    report_of(api, &home, number).map(|report| home.noted(report))
}

fn report_of(api: &dyn GithubApi, home: &Home, number: u64) -> Result<String, String> {
    let repo = &home.repo;
    let card = numbered_card(api, home, number)?;
    let failing: Vec<&Check> = card.checks.iter().filter(|check| check.failed()).collect();
    if failing.is_empty() {
        let pending = card
            .checks
            .iter()
            .filter(|check| check.status != "completed")
            .count();
        let read = card.checks.len();
        return Ok(match &card.unread {
            None => {
                format!("No failing checks on #{number}: {read} checks, {pending} still running.")
            }
            Some(unread) => format!(
                "No failing checks on #{number} among the {read} that were read, {pending} still running. \
                 {unread} One of the others may be failing."
            ),
        });
    }
    let names: Vec<&str> = failing
        .iter()
        .take(NAMED_CHECKS)
        .map(|check| check.name.as_str())
        .collect();
    let more = match failing.len() - names.len() {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    let mut parts = vec![format!(
        "{} failing on #{number}: {}{more}.",
        failing.len(),
        names.join(", ")
    )];
    parts.extend(card.unread.clone());
    let jobs: Vec<&&Check> = failing
        .iter()
        .filter(|check| check.actions)
        .take(FAILING_JOBS)
        .collect();
    let share = LOG_CAP / jobs.len().max(1);
    for check in failing
        .iter()
        .filter(|check| !check.actions)
        .take(NAMED_CHECKS)
    {
        parts.push(format!(
            "{} is not a GitHub Actions job, so there is no log of it here. See {}",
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

/// A run of comments, oldest first. `gap` is where some were not read, and how many.
#[derive(Default)]
struct Said {
    texts: Vec<String>,
    gap: Option<(usize, usize)>,
}

fn left_out(count: usize) -> String {
    format!("[{count} left out here, between the first and the newest]")
}

impl Said {
    fn size(&self) -> usize {
        self.texts.iter().map(|text| text.len() + 1).sum()
    }

    /// The comments within about `cap` bytes: the first ones and the newest, with a line where some are missing.
    fn fitted(&self, cap: usize) -> String {
        let (gap, unread) = self.gap.unwrap_or((self.texts.len(), 0));
        if self.size() <= cap {
            let mut lines = self.texts.clone();
            if unread > 0 {
                lines.insert(gap, left_out(unread));
            }
            return lines.join("\n");
        }
        if let ([only], 0) = (self.texts.as_slice(), unread) {
            return cap_text(only, cap);
        }
        let run = |texts: &mut dyn Iterator<Item = &String>, room: usize| {
            let mut kept: Vec<String> = Vec::new();
            let mut size = 0;
            for text in texts {
                if size + text.len() + 1 > room {
                    // One long comment is cut, so that neither end goes missing.
                    if kept.is_empty() {
                        kept.push(cap_text(text, room));
                    }
                    break;
                }
                size += text.len() + 1;
                kept.push(text.clone());
            }
            kept
        };
        let mut lines = run(&mut self.texts[..gap].iter(), cap / 4);
        let first = lines.len();
        let from = if unread > 0 { gap } else { first };
        let used: usize = lines.iter().map(|text| text.len() + 1).sum();
        let mut newest = run(
            &mut self.texts[from..].iter().rev(),
            cap.saturating_sub(used),
        );
        newest.reverse();
        let missing = self.texts.len() - first - newest.len() + unread;
        if missing > 0 {
            lines.push(left_out(missing));
        }
        lines.extend(newest);
        lines.join("\n")
    }
}

/// How much of `room` each size gets: small ones all they need, and what they leave goes to the others.
fn shares(sizes: &[usize], room: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by_key(|&at| sizes[at]);
    let mut given = vec![0; sizes.len()];
    let mut left = room;
    for (done, &at) in order.iter().enumerate() {
        given[at] = sizes[at].min(left / (sizes.len() - done));
        left -= given[at];
    }
    given
}

/// A thread for the model, cut to about [`THREAD_CAP`]: its description first, then each titled run of comments.
fn thread_text(intro: &str, runs: Vec<(String, Said)>) -> String {
    let runs: Vec<(String, Said)> = runs
        .into_iter()
        .filter(|(_, said)| !said.texts.is_empty())
        .collect();
    if runs.is_empty() {
        return cap_text(&format!("{intro}\n\nNo comments."), THREAD_CAP);
    }
    let sizes: Vec<usize> = runs.iter().map(|(_, said)| said.size()).collect();
    let spare = THREAD_CAP.saturating_sub(sizes.iter().sum());
    let mut text = cap_text(intro, spare.max(THREAD_CAP / 3));
    let shares = shares(&sizes, THREAD_CAP.saturating_sub(text.len()));
    for ((title, said), share) in runs.iter().zip(shares) {
        text.push_str(&format!("\n\n{title}:\n{}", said.fitted(share)));
    }
    text
}

/// The comments under `path`, which `of` counts under `count`. Of a thread longer than three pages the first page and
/// the last two are read.
fn comments_of(
    api: &dyn GithubApi,
    path: &str,
    of: &Value,
    count: &str,
    on_lines: bool,
) -> Result<Said, String> {
    let count = of.get(count).and_then(Value::as_u64).unwrap_or_default() as usize;
    let pages = count.div_ceil(PAGE).max(1);
    let skipped = pages.saturating_sub(3);
    let mut said = Said::default();
    for page in (1..=pages).filter(|page| *page == 1 || *page > 1 + skipped) {
        if page == 2 + skipped && skipped > 0 {
            said.gap = Some((said.texts.len(), skipped * PAGE));
        }
        let items = get(api, &paged(path, page))?;
        said.texts.extend(
            items
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| comment_text(item, on_lines)),
        );
    }
    Ok(said)
}

fn comment_text(item: &Value, on_line: bool) -> String {
    let who = item
        .get("user")
        .map(|user| str_of(user, "login"))
        .unwrap_or_default();
    let place = if on_line {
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
}

/// The reviews of a pull request and whether some past [`REVIEW_PAGES`] were not read.
fn reviews_of(api: &dyn GithubApi, root: &str, number: u64) -> Result<(Vec<Value>, bool), String> {
    let mut found = Vec::new();
    for page in 1..=REVIEW_PAGES {
        let answer = get(api, &paged(&format!("{root}/pulls/{number}/reviews"), page))?;
        let Value::Array(items) = answer else {
            return Ok((found, false));
        };
        let last = items.len() < PAGE;
        found.extend(items);
        if last {
            return Ok((found, false));
        }
    }
    Ok((found, true))
}

/// What each reviewer decided and wrote. A review that only holds line comments says nothing of its own.
fn reviews_text(reviews: &[Value]) -> Vec<String> {
    reviews
        .iter()
        .filter_map(|review| {
            let state = str_of(review, "state").to_lowercase().replace('_', " ");
            let body = str_of(review, "body").trim();
            if body.is_empty() && state == "commented" {
                return None;
            }
            let who = review
                .get("user")
                .map(|user| str_of(user, "login"))
                .unwrap_or_default();
            let when = match str_of(review, "submitted_at") {
                "" => "not sent yet",
                when => when,
            };
            let text = format!("- {who}: {state} ({when})");
            Some(if body.is_empty() {
                text
            } else {
                format!("{text}:\n{body}")
            })
        })
        .collect()
}

fn describe_pr(api: &dyn GithubApi, repo: &Repo, number: u64) -> Result<String, String> {
    let root = base(repo);
    let pr = get(api, &format!("{root}/pulls/{number}"))?;
    let comments = comments_of(
        api,
        &format!("{root}/issues/{number}/comments"),
        &pr,
        "comments",
        false,
    )?;
    let on_lines = comments_of(
        api,
        &format!("{root}/pulls/{number}/comments"),
        &pr,
        "review_comments",
        true,
    )?;
    let (reviews, more_reviews) = reviews_of(api, &root, number)?;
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
    let intro = format!(
        "#{number} {} ({state}, {from} into {into}, by {author})\n{}\n\n{}",
        str_of(&pr, "title"),
        str_of(&pr, "html_url"),
        str_of(&pr, "body").trim()
    );
    let only = if more_reviews {
        format!(" (only the first {} were read)", reviews.len())
    } else {
        String::new()
    };
    let reviews = Said {
        texts: reviews_text(&reviews),
        gap: None,
    };
    Ok(thread_text(
        &intro,
        vec![
            ("Comments".to_owned(), comments),
            (format!("Reviews{only}"), reviews),
            ("Review comments".to_owned(), on_lines),
        ],
    ))
}

fn describe_issue(api: &dyn GithubApi, repo: &Repo, number: u64) -> Result<String, String> {
    let root = base(repo);
    let issue = get(api, &format!("{root}/issues/{number}"))?;
    let comments = comments_of(
        api,
        &format!("{root}/issues/{number}/comments"),
        &issue,
        "comments",
        false,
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
    let intro = format!(
        "#{number} {} ({kind}, {}, by {author}{labels})\n{}\n\n{}",
        str_of(&issue, "title"),
        str_of(&issue, "state"),
        str_of(&issue, "html_url"),
        str_of(&issue, "body").trim()
    );
    Ok(thread_text(&intro, vec![("Comments".to_owned(), comments)]))
}

fn create_pr(api: &dyn GithubApi, home: &Home, args: &Value) -> Result<String, String> {
    let repo = &home.repo;
    let branch = match text(args, "head").trim() {
        "" => repo
            .branch
            .clone()
            .ok_or("Not on a branch. Give the branch to merge as head.")?,
        head => head.to_owned(),
    };
    let target = match text(args, "base").trim() {
        "" if home.default_branch.is_empty() => {
            return Err("GitHub did not name the default branch. Give base.".to_owned());
        }
        "" => home.default_branch.clone(),
        target => target.to_owned(),
    };
    // No branch name holds a colon, so one here already names the owner.
    let head = match &home.fork {
        Some(fork) if !branch.contains(':') => format!("{}:{branch}", fork.repo.owner),
        _ => branch.clone(),
    };
    let mut body = json!({
        "title": text(args, "title").trim(),
        "body": text(args, "body"),
        "head": head,
        "base": target,
        "draft": flag(args, "draft"),
    });
    // The owner alone does not tell two repositories of one organization apart.
    if let Some(fork) = home
        .fork
        .as_ref()
        .filter(|fork| fork.repo.owner.eq_ignore_ascii_case(&repo.owner))
    {
        body["head_repo"] = json!(fork.repo.name);
    }
    let reply = api.call("POST", &format!("{}/pulls", base(repo)), Some(&body))?;
    if !reply.ok() {
        let error = api_error(&reply);
        return Err(if reply.status == 422 && error.contains("head") {
            format!("{error} Push branch {branch} first.")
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

/// A repository as the user reads it in a question, with the number a comment goes to.
fn place(repo: &Repo, name: &str, args: &Value) -> String {
    let number = number_of(args)
        .filter(|_| name == "pr_comment")
        .map(|number| format!("#{number}"))
        .unwrap_or_default();
    format!("github.com/{}/{}{number}", repo.owner, repo.name)
}

fn posts(name: &str) -> bool {
    matches!(name, "pr_create" | "pr_comment")
}

/// Why a post was held back: the repository changed after the place was looked up.
fn moved(approved: &str, now: &str) -> String {
    format!(
        "This was to go to {approved}, and would now go to {now}. Nothing was posted. Call the tool again."
    )
}

/// Why a post to a repository that may be somebody else's was held back where no question was asked.
fn unasked(now: &str) -> String {
    format!(
        "This would go to {now}, which may belong to someone else, and the user has not agreed to it. Nothing was posted."
    )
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
    /// The last call whose place was looked up, and that place. The loop runs one that may go to
    /// somebody else's place only once the user agreed.
    asked: Option<(String, Value, String)>,
}

impl GithubGroup {
    pub fn new(api: Arc<dyn GithubApi>, repo: Arc<dyn RepoSource>, token: TokenSource) -> Self {
        Self {
            specs: parse_specs(include_str!("../../../../shared/tools/github.json")),
            api,
            repo,
            token,
            asked: None,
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

    /// Where a call posts to, for the question the user is asked: `github.com/owner/name`, with the number a comment
    /// goes to. None for a tool that only reads. The error is the call's result.
    pub fn posts_to(&self, name: &str, args: &Value) -> Result<Option<Destination>, String> {
        if !posts(name) {
            return Ok(None);
        }
        self.repo
            .repo()
            .and_then(|repo| home(self.api.as_ref(), &repo))
            .map(|home| {
                let home = home.meant(args);
                Some(Destination {
                    target: place(&home.repo, name, args),
                    others: home.others(self.api.as_ref()),
                })
            })
            .map_err(|error| self.failed(name, &error))
    }

    fn failed(&self, name: &str, error: &str) -> String {
        redact(
            &format!("TOOL ERROR ({name}): {error}"),
            (self.token)().as_deref(),
        )
    }

    /// Runs one tool and gives its result text, as the TS loop asks for it over IPC. `approved` is the place that was
    /// looked up and, where it may be somebody else's, agreed to: nothing is posted anywhere else, and nothing
    /// to a repository that may be somebody else's without it.
    pub fn call(&self, name: &str, args: &Value, approved: Option<&str>) -> String {
        let api = self.api.as_ref();
        let home = self
            .repo
            .repo()
            .and_then(|repo| home(api, &repo))
            .map(|home| home.meant(args))
            .and_then(|home| {
                let now = place(&home.repo, name, args);
                match approved {
                    Some(approved) if approved != now => Err(moved(approved, &now)),
                    None if posts(name) && home.others(api) => Err(unasked(&now)),
                    _ => Ok(home),
                }
            });
        let result = home.and_then(|home| {
            let (home, text) = match name {
                "pr_create" => create_pr(api, &home, args).map(|text| (home, text)),
                "pr_comment" => comment(api, &home.repo, args).map(|text| (home, text)),
                "pr_comments" => pr_of(api, home, args)
                    .and_then(|(home, n)| describe_pr(api, &home.repo, n).map(|text| (home, text))),
                "ci_logs" => pr_of(api, home, args)
                    .and_then(|(home, n)| report_of(api, &home, n).map(|text| (home, text))),
                "issue_read" => number_of(args)
                    .ok_or_else(|| "Give the issue number.".to_owned())
                    .and_then(|n| describe_issue(api, &home.repo, n))
                    .map(|text| (home, text)),
                other => Err(format!("Unknown tool {other}.")),
            }?;
            Ok(home.noted(text))
        });
        match result {
            Ok(text) => redact(
                &format!("TOOL RESULT ({name}):\n{text}"),
                (self.token)().as_deref(),
            ),
            Err(error) => self.failed(name, &error),
        }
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
        let asked = self.asked.take();
        let approved = asked
            .as_ref()
            .filter(|(tool, input, _)| tool == name && input == args)
            .map(|(_, _, place)| place.as_str());
        self.call(name, args, approved)
    }

    fn destination(&mut self, name: &str, args: &Value) -> Result<Option<Destination>, String> {
        let place = self.posts_to(name, args)?;
        self.asked = place
            .clone()
            .map(|place| (name.to_owned(), args.clone(), place.target));
        Ok(place)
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
