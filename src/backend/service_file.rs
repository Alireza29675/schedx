use std::path::PathBuf;

use anyhow::{Context, Result};

use crate::store::paths;
use crate::util::exe;

/// A service tick may keep going this long to serve jobs that are due
/// before the next one, such as `every 10s`.
pub const TICK_SECONDS: &str = "55";

/// Directories that service managers leave out but programs live in.
const USUAL_DIRS: &[&str] = &[
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "/usr/bin",
    "/bin",
    "/usr/sbin",
    "/sbin",
];

/// What goes into a service file.
pub struct ServiceSpec {
    pub exe: PathBuf,
    /// The data directory that the service works on.
    pub home: PathBuf,
    /// The PATH that jobs get.
    pub path: String,
}

impl ServiceSpec {
    /// A service for this user's setup as it is in the current shell, so
    /// that jobs find the same programs.
    pub fn current() -> Result<Self> {
        Ok(Self {
            exe: exe::stable().context("could not determine schedx binary path")?,
            home: paths::schedx_home()?,
            path: service_path(&std::env::var("PATH").unwrap_or_default()),
        })
    }
}

/// The given PATH without relative and duplicate entries, completed with the
/// usual directories.
fn service_path(current: &str) -> String {
    let mut dirs: Vec<&str> = Vec::new();
    for dir in current.split(':').chain(USUAL_DIRS.iter().copied()) {
        if dir.starts_with('/') && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs.join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_is_absolute_unique_and_complete() {
        let path = service_path("/me/bin::.:/usr/bin:node_modules/.bin:/me/bin");
        assert!(path.starts_with("/me/bin:/usr/bin:/opt/homebrew/bin:"));
        assert_eq!(path.matches("/me/bin").count(), 1);
        assert!(!path.contains("node_modules"));
    }
}
