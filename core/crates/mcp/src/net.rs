//! The network seam. The MCP, registry and sign-in code talk to this trait, so tests answer with canned responses.

use std::future::Future;
use std::time::Duration;

use crate::http::is_event_stream;

/// Bytes of one answer. The largest picture the app reads is 20 MB, which base64 makes 27 MB.
pub const MAX_ANSWER_BYTES: usize = 32 * 1024 * 1024;

/// What the person and the model are told about an answer that was not read to its end.
pub fn answer_too_large(server: &str) -> String {
    format!(
        "The {server} server's answer is larger than {} MB, the most Draggy reads from one answer.",
        MAX_ANSWER_BYTES / (1024 * 1024)
    )
}

/// The verbs the MCP code uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Delete,
}

impl Method {
    /// The verb as it is written on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Delete => "DELETE",
        }
    }
}

/// One outgoing request. The body is already encoded; the timeout is the reference's per-call limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    pub timeout: Duration,
}

/// A status, its headers and the whole body. Headers keep the order the server sent them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Response {
    /// A status in the 2xx range, as `Response.ok` reports it.
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// The first value of a header, matched without regard to case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Why no response arrived. The text never includes the request URL, so a query cannot leak through it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NetError {
    #[error("request timed out")]
    Timeout,
    #[error("the answer is larger than {} MB", MAX_ANSWER_BYTES / (1024 * 1024))]
    TooLarge,
    #[error("No server was found under that name.")]
    NotFound,
    #[error("Nothing answers at that address.")]
    Refused,
    #[error("The server's certificate is not one this computer trusts.")]
    Certificate,
    #[error("The connection to the server failed.")]
    Unreachable,
    #[error("{0}")]
    Failed(String),
}

/// Sends one request and returns its response. Implementations must not panic.
pub trait Http: Send + Sync {
    fn send(&self, request: Request) -> impl Future<Output = Result<Response, NetError>> + Send;

    /// As `send`, for an answer that may come as an event stream. `heard` gets the events in order as they arrive, and once
    /// it returns true the rest of the stream is left unread. By default it gets them all at the end.
    fn send_heard(
        &self,
        request: Request,
        heard: &(dyn Fn(&str) -> bool + Send + Sync),
    ) -> impl Future<Output = Result<Response, NetError>> + Send {
        async move {
            let response = self.send(request).await?;
            if response.ok() && is_event_stream(response.header("content-type")) {
                heard(&response.body);
            }
            Ok(response)
        }
    }

    /// The client for one sign-in to `server`, or `None` when this one will do. A server names the addresses its sign-in
    /// uses, so the network client keeps a public server's sign-in on the public internet.
    fn for_sign_in(
        &self,
        _server: &str,
    ) -> impl Future<Output = Result<Option<Self>, String>> + Send
    where
        Self: Sized,
    {
        std::future::ready(Ok(None))
    }

    /// Opens an event stream and hands its text to `heard` until the server ends it. The response comes without the
    /// body, and the request's timeout covers only the wait for its status. By default no server offers a stream.
    fn listen(
        &self,
        _request: Request,
        _heard: &(dyn Fn(&str) + Send + Sync),
    ) -> impl Future<Output = Result<Response, NetError>> + Send {
        std::future::ready(Ok(Response {
            status: 405,
            headers: Vec::new(),
            body: String::new(),
        }))
    }
}
