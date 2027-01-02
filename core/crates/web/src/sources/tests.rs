use std::future::{Future, ready};
use std::sync::Mutex;

use serde_json::json;

use super::*;
use crate::http::HttpResponse;

#[test]
fn pypi_takes_only_exact_package_names() {
    assert_eq!(pypi_name("  Requests "), Some("requests".to_owned()));
    assert_eq!(
        pypi_name("zope.interface"),
        Some("zope.interface".to_owned())
    );
    assert_eq!(pypi_name("python tools"), None);
    assert_eq!(pypi_name("-leading"), None);
    assert_eq!(pypi_name(""), None);
}

/// GitHub answers one repository; every other service is rate limited. Records each request.
#[derive(Default)]
struct OnlyGithub(Mutex<Vec<HttpRequest>>);

impl HttpClient for OnlyGithub {
    fn send(
        &self,
        request: HttpRequest,
    ) -> impl Future<Output = Result<HttpResponse, HttpError>> + Send {
        let github = request.url.starts_with("https://api.github.com/");
        let final_url = request.url.clone();
        self.0.lock().unwrap().push(request);
        ready(Ok(if github {
            HttpResponse {
                    status: 200,
                    body: r#"{"items":[{"full_name":"a/b","html_url":"https://github.com/a/b","description":"d","language":"Rust","stargazers_count":3}]}"#.to_owned(),
                    final_url,
                }
        } else {
            HttpResponse {
                status: 429,
                body: String::new(),
                final_url,
            }
        }))
    }
}

#[test]
fn a_code_search_merges_what_answered_and_sends_the_github_key() {
    let http = OnlyGithub::default();
    let keys = SourceKeys {
        openalex: String::new(),
        github: "token".to_owned(),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let outcome = runtime.block_on(search_source(&http, "code", "serde", "3.0.0", &keys));
    assert_eq!(outcome.status, Status::Ok);
    assert_eq!(outcome.provider, Some("code"));
    assert_eq!(outcome.tried, ["github", "npm", "pypi", "crates"]);
    assert_eq!(outcome.results[0].url, "https://github.com/a/b");
    let sent = http.0.lock().unwrap();
    let github = sent
        .iter()
        .find(|request| request.url.starts_with("https://api.github.com/"))
        .unwrap();
    assert!(
        github
            .headers
            .contains(&("Authorization".to_owned(), "Bearer token".to_owned()))
    );
    assert!(github.headers.contains(&(
        "User-Agent".to_owned(),
        "Draggy/3.0.0 (+https://draggy.org)".to_owned()
    )));
}

#[test]
fn every_service_down_is_unavailable_and_an_unknown_kind_is_empty() {
    let http = OnlyGithub::default();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let papers = runtime.block_on(search_source(
        &http,
        "papers",
        "q",
        "1",
        &SourceKeys::default(),
    ));
    assert_eq!(papers.status, Status::Unavailable);
    assert!(papers.results.is_empty());
    let other = runtime.block_on(search_source(
        &http,
        "maps",
        "q",
        "1",
        &SourceKeys::default(),
    ));
    assert_eq!(other.status, Status::Empty);
    assert!(other.tried.is_empty());
}

/// Six repositories, four npm packages, one PyPI package and four crates, each numbered in its own order.
struct EveryRegistry;

impl HttpClient for EveryRegistry {
    fn send(
        &self,
        request: HttpRequest,
    ) -> impl Future<Output = Result<HttpResponse, HttpError>> + Send {
        let rows = |count: usize, row: fn(usize) -> Value| (1..=count).map(row).collect::<Value>();
        let body = match request.url.split('/').nth(2) {
            Some("api.github.com") => json!({ "items": rows(6, |n| {
                json!({ "full_name": format!("github{n}"), "html_url": format!("https://github.com/a/{n}") })
            }) }),
            Some("registry.npmjs.org") => json!({ "objects": rows(4, |n| {
                json!({ "package": { "name": format!("npm{n}") } })
            }) }),
            Some("pypi.org") => json!({ "info": { "name": "pypi1", "summary": "s" } }),
            _ => json!({ "crates": rows(4, |n| json!({ "name": format!("crate{n}") })) }),
        };
        ready(Ok(HttpResponse {
            status: 200,
            body: body.to_string(),
            final_url: request.url,
        }))
    }
}

#[test]
fn a_code_search_shows_every_registry() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let keys = SourceKeys::default();
    let outcome = runtime.block_on(search_source(&EveryRegistry, "code", "serde", "1", &keys));
    let sources: Vec<&str> = outcome.results.iter().map(|row| row.source).collect();
    assert_eq!(
        sources,
        [
            "github", "npm", "pypi", "crates", "github", "npm", "crates", "github", "npm", "crates"
        ]
    );
    // Each keeps its own order.
    let urls: Vec<&str> = outcome.results.iter().map(|row| row.url.as_str()).collect();
    assert_eq!(
        [urls[0], urls[4], urls[7]],
        [
            "https://github.com/a/1",
            "https://github.com/a/2",
            "https://github.com/a/3"
        ]
    );
}
