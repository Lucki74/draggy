//! Asks the model host whether the network is up, and keeps the transition log.

use std::time::Duration;

use crate::http::{HttpClient, HttpError, HttpRequest, Method};

/// Hugging Face is the only host Draggy needs, so it is the one asked. Google is never contacted.
pub const PROBE_URL: &str = "https://huggingface.co/api/models?limit=1";
// TS quirk: the CJS timeout is idle-socket (req.setTimeout). This one caps the whole request, so a slow trickle can outlast it.
const TIMEOUT: Duration = Duration::from_secs(3);

/// Holds the last answer so only changes are logged.
pub struct Connectivity<H> {
    http: H,
    last_online: Option<bool>,
}

impl<H: HttpClient> Connectivity<H> {
    pub fn new(http: H) -> Self {
        Self {
            http,
            last_online: None,
        }
    }

    /// Asks the probe, and once more when no answer came: the first request after a cold start can pass the timeout.
    pub async fn check(&mut self) -> bool {
        let mut answer = self.probe().await;
        if answer.is_err() {
            answer = self.probe().await;
        }
        let reason = match answer {
            // Too many requests is still an answer from a host that can be reached.
            Ok(200..400 | 429) => None,
            Ok(status) => Some(format!("status {status}")),
            Err(HttpError::Timeout) => Some("timeout".to_owned()),
            Err(HttpError::Failed(_)) => Some("no connection".to_owned()),
        };
        let online = reason.is_none();
        match self.last_online {
            Some(previous) if previous != online => {
                if online {
                    tracing::info!(target: "net", "back online");
                } else {
                    tracing::info!(target: "net", "went offline");
                }
            }
            None => {
                if let Some(reason) = reason {
                    tracing::warn!(target: "net", reason, "offline at first check");
                }
            }
            _ => {}
        }
        self.last_online = Some(online);
        online
    }

    /// One HEAD request to the probe, and the status it answers with.
    async fn probe(&self) -> Result<u16, HttpError> {
        let request = HttpRequest {
            method: Method::Head,
            url: PROBE_URL.to_owned(),
            headers: Vec::new(),
            timeout: TIMEOUT,
            follow_redirects: false,
            page: false,
        };
        Ok(self.http.send(request).await?.status)
    }
}
