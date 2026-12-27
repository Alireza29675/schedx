use std::process::Command;

use anyhow::{Result, bail};

use crate::backend;
use crate::output::emit;
use crate::store::paths;
use crate::upgrade::{self, CURRENT_VERSION, InstallMethod};
use crate::util::exe;

pub fn execute(force: bool, json: bool) -> Result<()> {
    let latest = upgrade::fetch_latest_version()?;
    if !force && !upgrade::is_newer(CURRENT_VERSION, &latest) {
        let value = serde_json::json!({
            "status": "up_to_date",
            "current_version": CURRENT_VERSION,
        });
        return emit(json, &value, || {
            format!("schedx {CURRENT_VERSION} is the latest version.")
        });
    }

    // Progress goes to stderr: stdout is for the result.
    eprintln!("Upgrading schedx from {CURRENT_VERSION} to {latest}...");
    let method = match upgrade::detect_install_method() {
        InstallMethod::Cargo => {
            upgrade::cargo::execute()?;
            "cargo"
        }
        InstallMethod::Binary => {
            upgrade::binary::execute(&latest)?;
            "binary"
        }
    };
    if let Err(e) = refresh_service() {
        eprintln!("Warning: could not update the system service: {e:#}");
    }

    let value = serde_json::json!({
        "status": "upgraded",
        "previous_version": CURRENT_VERSION,
        "new_version": latest,
        "method": method,
    });
    emit(json, &value, || {
        format!("schedx is now at version {latest}.")
    })
}

/// Have the new version write the service files, in case it changed them.
fn refresh_service() -> Result<()> {
    let Ok(service) = backend::detect() else {
        return Ok(());
    };
    let status = service.status();
    if !status.installed || status.home != Some(paths::schedx_home()?) {
        return Ok(());
    }
    let output = Command::new(exe::stable()?)
        .args(["service", "install", "--keep-path"])
        .output()?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(())
}
