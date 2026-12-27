use std::process::Command;

use anyhow::{Result, bail};

/// Perform a cargo-based upgrade. Cargo reports its progress on stderr.
pub fn execute() -> Result<()> {
    eprintln!("Running: cargo install schedx --locked --force");
    let status = Command::new("cargo")
        .args(["install", "schedx", "--locked", "--force"])
        .status()?;
    if !status.success() {
        bail!("cargo install failed: {status}");
    }
    Ok(())
}
