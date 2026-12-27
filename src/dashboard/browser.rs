use std::net::ToSocketAddrs;
use std::process::{Command, Stdio};
use std::time::Duration;

use super::auth;
use super::server::base_url;
use crate::engine::lock::FileLock;

/// Open a URL in the default browser. Silently does nothing where there is
/// none: the URL is printed as well.
pub fn open(url: &str) {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(program)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok();
}

pub struct RunningDashboard {
    pub url_with_token: String,
    pub url_for_browser: String,
    pub read_only: bool,
}

/// Is a dashboard of the same data directory already running at this
/// address? If so, only it can give out login codes.
pub fn running_dashboard(host: &str, port: u16) -> Option<RunningDashboard> {
    // Never show the token to a stranger that merely took the port.
    let mut addresses = (host, port).to_socket_addrs().ok()?;
    if !addresses.any(FileLock::is_dashboard_locked) {
        return None;
    }
    let token = auth::saved_token()?;
    let base = base_url(host, port);
    let answer: serde_json::Value = ureq::post(format!("{base}/api/login-code"))
        .config()
        .timeout_global(Some(Duration::from_secs(2)))
        .proxy(None)
        .build()
        .header("Authorization", format!("Bearer {token}"))
        .send_empty()
        .ok()?
        .body_mut()
        .read_json()
        .ok()?;
    let code = answer["code"].as_str()?;
    Some(RunningDashboard {
        url_with_token: format!("{base}/#token={token}"),
        url_for_browser: format!("{base}/#code={code}"),
        read_only: answer["read_only"].as_bool()?,
    })
}
