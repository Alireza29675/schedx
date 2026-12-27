use std::io::Read;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use super::logger::RunLog;
use super::process::{Ending, stop_requested};
use crate::fail;
use crate::model::action::HttpMethod;

const MAX_RESPONSE_LOG_BYTES: u64 = 256 * 1024;
pub const MAX_BODY_BYTES: usize = 1024 * 1024;

#[derive(Clone)]
pub struct Call {
    pub url: String,
    pub method: HttpMethod,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    /// Zero means no limit.
    pub timeout: Duration,
    pub allow_http: bool,
}

enum Reply {
    Response { status: u16, body: Vec<u8> },
    TimedOut,
}

/// Send the request. A 2xx answer counts as exit code 0, any other HTTP
/// status becomes the exit code, and a failed connection is 1.
pub fn call(call: &Call, log: &mut RunLog) -> Result<Ending> {
    check_url(&call.url, call.allow_http)?;
    if call.body.as_ref().is_some_and(|b| b.len() > MAX_BODY_BYTES) {
        bail!("the webhook body exceeds 1 MiB");
    }

    // On its own thread so that a stop request does not wait for the server.
    let (sender, receiver) = mpsc::channel();
    let request = call.clone();
    std::thread::spawn(move || sender.send(send(&request)).ok());
    let reply = loop {
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(reply) => break reply,
            Err(RecvTimeoutError::Timeout) if stop_requested() => return Ok(Ending::Stopped),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => bail!("the webhook thread died"),
        }
    };

    match reply {
        Ok(Reply::Response { status, body }) => {
            log.write(format!("HTTP {status}\n").as_bytes());
            log.write(&body);
            if !body.is_empty() && !body.ends_with(b"\n") {
                log.write(b"\n");
            }
            Ok(Ending::Exited(if (200..300).contains(&status) {
                0
            } else {
                i32::from(status)
            }))
        }
        Ok(Reply::TimedOut) => Ok(Ending::TimedOut),
        Err(e) => {
            log.note(&format!("request failed: {e:#}"));
            Ok(Ending::Exited(1))
        }
    }
}

/// Webhooks go over HTTPS unless plain HTTP was allowed explicitly.
pub fn check_url(url: &str, allow_http: bool) -> Result<()> {
    let parsed = match url::Url::parse(url) {
        Ok(parsed) => parsed,
        Err(e) => fail!(Usage, "Invalid webhook URL: {e}"),
    };
    match parsed.scheme() {
        "https" => Ok(()),
        "http" if allow_http => Ok(()),
        "http" => fail!(
            Security,
            "HTTP webhooks are blocked by default, because anyone on the way can read them.\n\
             To allow them: schedx config allow_insecure_http true"
        ),
        _ => fail!(
            Security,
            "Only http:// and https:// webhook URLs are supported."
        ),
    }
}

fn send(call: &Call) -> Result<Reply> {
    let timeout = (!call.timeout.is_zero()).then_some(call.timeout);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(timeout)
        // Log what the server says about a failure instead of dropping it.
        .http_status_as_error(false)
        // Also stops redirects from https down to http.
        .https_only(!call.allow_http)
        .build()
        .into();

    let mut request = ureq::http::Request::builder()
        .method(call.method.to_string().as_str())
        .uri(&call.url);
    let mut has_content_type = false;
    for (key, value) in &call.headers {
        has_content_type |= key.eq_ignore_ascii_case("content-type");
        request = request.header(key, value);
    }
    let takes_body = matches!(
        call.method,
        HttpMethod::Post | HttpMethod::Put | HttpMethod::Patch
    );
    let result = if takes_body {
        if call.body.is_some() && !has_content_type {
            request = request.header("Content-Type", "application/json");
        }
        let body = call.body.clone().unwrap_or_default();
        agent.run(request.body(body).context("invalid request")?)
    } else {
        agent.run(request.body(()).context("invalid request")?)
    };

    match result {
        Ok(mut response) => {
            let mut body = Vec::new();
            // A cut-off or unreadable body does not change the verdict.
            response
                .body_mut()
                .as_reader()
                .take(MAX_RESPONSE_LOG_BYTES)
                .read_to_end(&mut body)
                .ok();
            Ok(Reply::Response {
                status: response.status().as_u16(),
                body,
            })
        }
        Err(ureq::Error::Timeout(_)) => Ok(Reply::TimedOut),
        Err(e) => Err(e.into()),
    }
}
