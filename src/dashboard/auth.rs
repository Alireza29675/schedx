use std::fs;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::store::atomic::atomic_write;
use crate::store::paths;

const TOKEN_LENGTH: usize = 40;
const CODE_LIFETIME: Duration = Duration::from_secs(120);

/// Who may use the API.
///
/// The token stays the same across restarts, so that an open tab keeps
/// working. Opening a browser would show it to other users in the process
/// list; the browser gets a code instead, which works once and not for long.
pub struct Auth {
    token: String,
    codes: Mutex<Vec<(String, Instant)>>,
}

impl Auth {
    pub fn load() -> Result<Self> {
        Ok(Self {
            token: load_or_create_token()?,
            codes: Mutex::new(Vec::new()),
        })
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// Check an `Authorization` header.
    pub fn allows(&self, header: Option<&str>) -> bool {
        header
            .and_then(|value| value.strip_prefix("Bearer "))
            .is_some_and(|token| same(token, &self.token))
    }

    pub fn new_code(&self) -> String {
        let code = random_text(24);
        let mut codes = self.codes.lock().expect("no panics while locked");
        codes.retain(|(_, issued)| issued.elapsed() < CODE_LIFETIME);
        codes.push((code.clone(), Instant::now()));
        code
    }

    /// Exchange a code for the token. Each code works once.
    pub fn redeem(&self, code: &str) -> Option<&str> {
        let mut codes = self.codes.lock().expect("no panics while locked");
        let position = codes
            .iter()
            .position(|(known, issued)| same(known, code) && issued.elapsed() < CODE_LIFETIME)?;
        codes.remove(position);
        Some(&self.token)
    }
}

/// The token in use, if there is one.
pub fn saved_token() -> Option<String> {
    let text = fs::read_to_string(paths::dashboard_token_file().ok()?).ok()?;
    let token = text.trim();
    (token.len() >= TOKEN_LENGTH).then(|| token.to_string())
}

fn load_or_create_token() -> Result<String> {
    if let Some(token) = saved_token() {
        return Ok(token);
    }
    let token = random_text(TOKEN_LENGTH);
    atomic_write(&paths::dashboard_token_file()?, token.as_bytes())?;
    Ok(token)
}

fn random_text(length: usize) -> String {
    const ALPHABET: &str = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    nanoid::nanoid!(length, &ALPHABET.chars().collect::<Vec<_>>())
}

/// Compare without telling by the time it takes how much was right.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |difference, (x, y)| difference | (x ^ y))
            == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_work_once_and_tokens_must_match() {
        let auth = Auth {
            token: "secret".to_string(),
            codes: Mutex::new(Vec::new()),
        };
        let code = auth.new_code();
        assert_eq!(auth.redeem("wrong"), None);
        assert_eq!(auth.redeem(&code), Some("secret"));
        assert_eq!(auth.redeem(&code), None);

        assert!(auth.allows(Some("Bearer secret")));
        for bad in [None, Some("secret"), Some("Bearer secreT"), Some("Bearer ")] {
            assert!(!auth.allows(bad), "{bad:?}");
        }
    }
}
