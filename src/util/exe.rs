//! Finding programs, including schedx itself.

use std::path::{Path, PathBuf};

/// The running binary. After an in-place upgrade Linux reports the old,
/// deleted file; its path then holds the new version.
pub fn current() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    if exe.exists() {
        return Ok(exe);
    }
    let text = exe.to_string_lossy();
    Ok(text
        .strip_suffix(" (deleted)")
        .map_or_else(|| exe.clone(), PathBuf::from))
}

/// The path to put in long-lived files such as service units: the name on
/// PATH that leads to this binary. Package managers resolve that name anew
/// on every upgrade, while the real path contains the version.
pub fn stable() -> std::io::Result<PathBuf> {
    let exe = current()?;
    let real = exe.canonicalize().unwrap_or_else(|_| exe.clone());
    let path = std::env::var("PATH").unwrap_or_default();
    let on_path = std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("schedx"))
        .find(|candidate| candidate.canonicalize().is_ok_and(|c| c == real));
    Ok(on_path.unwrap_or(exe))
}

/// Resolve a program like the OS would when starting it.
pub fn find(program: &str, path: &str) -> Option<PathBuf> {
    if program.contains('/') {
        let candidate = PathBuf::from(program);
        return is_executable(&candidate).then_some(candidate);
    }
    std::env::split_paths(path)
        .map(|dir| dir.join(program))
        .find(|candidate| is_executable(candidate))
}

pub fn is_on_path(program: &str) -> bool {
    find(program, &std::env::var("PATH").unwrap_or_default()).is_some()
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}
