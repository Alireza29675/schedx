use std::process::{Command, Stdio};
use std::time::Duration;

use super::auth;
use super::server::base_url;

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

pub struct DashboardUrl {
    pub with_token: String,
    pub for_browser: String,
}

/// Is a dashboard of the same data directory already running at this
/// address? If so, only it can give out login codes.
pub fn running_dashboard(host: &str, port: u16) -> Option<DashboardUrl> {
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
    Some(DashboardUrl {
        with_token: format!("{base}/#token={token}"),
        for_browser: format!("{base}/#code={code}"),
    })
}
