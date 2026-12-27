use anyhow::Result;

use crate::backend::{self, ServiceSpec};
use crate::output::emit;
use crate::upgrade::{self, CURRENT_VERSION, InstallMethod};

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

/// Write the service files anew, in case the new version changed them. They
/// keep the PATH from when they were installed.
fn refresh_service() -> Result<()> {
    let Ok(service) = backend::detect() else {
        return Ok(());
    };
    let status = service.status();
    let mut spec = ServiceSpec::current()?;
    if status.installed && status.home.as_ref() == Some(&spec.home) {
        if let Some(path) = status.path {
            spec.path = path;
        }
        service.install(&spec)?;
    }
    Ok(())
}
