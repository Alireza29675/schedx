use std::net::{IpAddr, TcpListener};
use std::sync::Arc;

use anyhow::{Context as _, Result};
use serde_json::{Value, json};

use super::api::{self, ApiRequest, Context};
use super::auth::Auth;
use super::history_cache::HistoryCache;
use super::http::{self, Request, Response};
use crate::engine::lock::FileLock;
use crate::error::{self, Kind, kind_of};

const SECURITY_HEADERS: [(&str, &str); 5] = [
    (
        "Content-Security-Policy",
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; \
         connect-src 'self'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'",
    ),
    ("X-Content-Type-Options", "nosniff"),
    ("X-Frame-Options", "DENY"),
    ("Referrer-Policy", "no-referrer"),
    ("Cache-Control", "no-store"),
];

/// Files of the user interface, by the path they are served at.
macro_rules! assets {
    ($($path:literal),+ $(,)?) => {
        &[$((concat!("/", $path), include_str!(concat!("assets/", $path)))),+]
    };
}

const ASSETS: &[(&str, &str)] = assets![
    "index.html",
    "app.css",
    "icon.svg",
    "js/api.js",
    "js/app.js",
    "js/charts.js",
    "js/dom.js",
    "js/format.js",
    "js/job-actions.js",
    "js/job-form.js",
    "js/run-table.js",
    "js/widgets.js",
    "js/pages/health.js",
    "js/pages/job.js",
    "js/pages/jobs.js",
    "js/pages/manifests.js",
    "js/pages/overview.js",
    "js/pages/run.js",
    "js/pages/runs.js",
    "js/pages/settings.js",
];

pub struct Options {
    pub host: String,
    pub port: u16,
    pub read_only: bool,
}

/// A running server. It lives in background threads until the process ends.
pub struct Server {
    context: Arc<Context>,
    base_url: String,
    local: bool,
    /// Shows other schedx processes that it is us who listen here.
    _lock: Option<FileLock>,
}

impl Server {
    pub fn start(options: Options) -> Result<Self> {
        let Options {
            host,
            port,
            read_only,
        } = options;
        let listener = TcpListener::bind((host.as_str(), port))
            .with_context(|| format!("cannot serve the dashboard at {host}:{port}"))?;
        // The port differs from the wanted one when that is 0.
        let address = listener.local_addr()?;

        let local = is_loopback(&host);
        let context = Arc::new(Context {
            auth: Auth::load()?,
            history: HistoryCache::default(),
            read_only,
        });
        let shared = Arc::clone(&context);
        http::serve(listener, move |request| respond(request, &shared, local));
        Ok(Self {
            context,
            base_url: base_url(&host, address.port()),
            local,
            _lock: FileLock::try_dashboard(address)?,
        })
    }

    /// Can only this computer connect?
    pub fn is_local(&self) -> bool {
        self.local
    }

    /// For the user to click or copy.
    pub fn url_with_token(&self) -> String {
        format!("{}/#token={}", self.base_url, self.context.auth.token())
    }

    /// For passing to another program, see [`Auth`].
    pub fn url_for_browser(&self) -> String {
        format!("{}/#code={}", self.base_url, self.context.auth.new_code())
    }
}

pub fn base_url(host: &str, port: u16) -> String {
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V6(ip)) => format!("http://[{ip}]:{port}"),
        _ => format!("http://{host}:{port}"),
    }
}

fn is_loopback(host: &str) -> bool {
    host == "localhost" || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn respond(request: Result<&Request, &str>, context: &Context, local: bool) -> Response {
    let request = match request {
        Ok(request) => request,
        Err(message) => return error_response(&error::new(Kind::Usage, message)),
    };
    if local && !names_this_computer(request) {
        // Another site's name that was made to point here (DNS rebinding).
        return error_response(&error::new(Kind::Security, "Unexpected host name."));
    }
    if !request.target.starts_with("/api/") {
        return asset_response(request);
    }
    match handle_api(request, context) {
        Ok(value) => json_response(200, &value),
        Err(e) => error_response(&e),
    }
}

fn names_this_computer(request: &Request) -> bool {
    request.header("Host").is_some_and(|host| {
        let name = match host.rsplit_once(':') {
            Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
            _ => host,
        };
        is_loopback(name.trim_matches(['[', ']']))
    })
}

fn handle_api(request: &Request, context: &Context) -> Result<Value> {
    let authorized = context.auth.allows(request.header("Authorization"));
    let request = ApiRequest::new(&request.method, &request.target, &request.body)?;
    api::handle(context, &request, authorized)
}

fn asset_response(request: &Request) -> Response {
    let path = match request.target.split('?').next() {
        Some("/") | None => "/index.html",
        Some(path) => path,
    };
    match ASSETS.iter().find(|(known, _)| *known == path) {
        Some((path, content)) if request.method == "GET" => {
            reply(200, content_type(path), content.as_bytes().to_vec())
        }
        _ => reply(404, "text/plain; charset=utf-8", b"Not found".to_vec()),
    }
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        _ => "text/javascript; charset=utf-8",
    }
}

fn json_response(status: u16, value: &Value) -> Response {
    reply(
        status,
        "application/json; charset=utf-8",
        value.to_string().into_bytes(),
    )
}

fn error_response(error: &anyhow::Error) -> Response {
    let kind = kind_of(error);
    let status = match kind {
        Kind::NotFound => 404,
        Kind::Security => 403,
        Kind::Unauthorized => 401,
        Kind::Busy => 409,
        Kind::Backend => 503,
        Kind::Internal | Kind::JobFailed => 500,
        Kind::Usage | Kind::Schedule => 400,
    };
    let message = format!("{error:#}");
    json_response(
        status,
        &json!({ "error": { "code": kind.as_str(), "message": message } }),
    )
}

fn reply(status: u16, content_type: &'static str, content: Vec<u8>) -> Response {
    let mut headers = SECURITY_HEADERS.to_vec();
    headers.push(("Content-Type", content_type));
    Response {
        status,
        headers,
        content,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// A file that is not in the list would only be missed in the browser.
    #[test]
    fn every_asset_file_is_served() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/dashboard/assets");
        let mut open = vec![root.clone()];
        let mut count = 0;
        while let Some(dir) = open.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    open.push(path);
                    continue;
                }
                let served = format!("/{}", path.strip_prefix(&root).unwrap().display());
                assert!(ASSETS.iter().any(|(known, _)| *known == served), "{served}");
                count += 1;
            }
        }
        assert_eq!(count, ASSETS.len());
    }

    #[test]
    fn only_this_computer_is_loopback() {
        for host in ["localhost", "127.0.0.1", "127.1.2.3", "::1"] {
            assert!(is_loopback(host), "{host}");
        }
        for host in [
            "0.0.0.0",
            "192.168.1.5",
            "example.com",
            "127.0.0.1.example.com",
        ] {
            assert!(!is_loopback(host), "{host}");
        }
        assert_eq!(base_url("::1", 80), "http://[::1]:80");
    }
}
