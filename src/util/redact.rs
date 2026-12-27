//! Hides likely secrets before anything is displayed.

/// Stands in for a hidden value.
pub const PLACEHOLDER: &str = "***REDACTED***";

/// Whole names that mean a secret.
const SECRET_NAMES: &[&str] = &[
    "auth",
    "authorization",
    "cookie",
    "credentials",
    "key",
    "sig",
    "signature",
];

/// Words that mean a secret wherever they occur in a name.
const SECRET_WORDS: &[&str] = &[
    "token", "secret", "password", "passwd", "apikey", "api-key", "cookie",
];

/// Does a header, variable, option, or query parameter name a secret?
pub fn is_secret_name(raw: &str) -> bool {
    let name = raw
        .trim()
        .trim_start_matches('-')
        .to_ascii_lowercase()
        .replace('_', "-");
    SECRET_NAMES.contains(&name.as_str())
        || name.ends_with("-key")
        || name.ends_with("-authorization")
        || SECRET_WORDS.iter().any(|word| name.contains(word))
}

/// The value, or a placeholder when its name says that it is a secret.
pub fn redact_value(name: &str, value: &str) -> String {
    if is_secret_name(name) {
        PLACEHOLDER.to_string()
    } else {
        value.to_string()
    }
}

/// Hide credentials in a URL: user info, secret query parameters, and the
/// path of webhook services where the path itself is the secret.
pub fn redact_url(raw: &str) -> String {
    let Ok(mut url) = url::Url::parse(raw) else {
        return raw.to_string();
    };
    if !url.username().is_empty() || url.password().is_some() {
        url.set_username("***").ok();
        url.set_password(Some("***")).ok();
    }
    if url.query_pairs().any(|(key, _)| is_secret_name(&key)) {
        let pairs: Vec<(String, String)> = url
            .query_pairs()
            .map(|(key, value)| (key.to_string(), redact_value(&key, &value)))
            .collect();
        url.query_pairs_mut().clear().extend_pairs(pairs);
    }
    let secret_path = match url.host_str() {
        Some("hooks.slack.com") => Some("/services/***"),
        Some("discord.com" | "discordapp.com") if url.path().starts_with("/api/webhooks/") => {
            Some("/api/webhooks/***")
        }
        _ => None,
    };
    if let Some(path) = secret_path {
        url.set_path(path);
    }
    url.to_string()
}

/// Hide secret arguments, leaving everything else exactly as written.
pub fn redact_command(command: &str) -> String {
    let mut out = String::with_capacity(command.len());
    let mut hide_next = false;
    for piece in command.split_inclusive(char::is_whitespace) {
        let word = piece.trim_end();
        let space = &piece[word.len()..];
        if word.is_empty() {
            out.push_str(space);
            continue;
        }
        if hide_next && !word.starts_with('-') {
            out.push_str(PLACEHOLDER);
            // `Authorization: Bearer abc` has its secret one word later.
            hide_next = matches!(word.to_ascii_lowercase().as_str(), "bearer" | "basic");
        } else {
            let (shown, more) = redact_word(word);
            out.push_str(&shown);
            hide_next = more;
        }
        out.push_str(space);
    }
    out
}

/// Hide secret values in a list of arguments.
pub fn redact_args(args: &[String]) -> Vec<String> {
    let mut hide_next = false;
    args.iter()
        .map(|arg| {
            if std::mem::take(&mut hide_next) {
                return PLACEHOLDER.to_string();
            }
            let (shown, more) = redact_word(arg);
            hide_next = more;
            shown
        })
        .collect()
}

/// Redact one word. The flag tells whether the next word is a secret.
fn redact_word(word: &str) -> (String, bool) {
    let bare = word.trim_matches(['"', '\'']);
    if bare.contains("://") {
        return (word.replace(bare, &redact_url_words(bare)), false);
    }
    if let Some((name, value)) = word.split_once('=') {
        let name_only = name.trim_matches(['"', '\'']);
        if !value.is_empty() && is_secret_name(name_only) {
            return (format!("{name}={PLACEHOLDER}"), false);
        }
        return (word.to_string(), false);
    }
    let names_secret = |name: &str| {
        // A plain word such as `token` is an argument, not an option.
        (bare.starts_with('-') || bare.ends_with(':')) && is_secret_name(name)
    };
    (word.to_string(), names_secret(bare.trim_end_matches(':')))
}

/// `redact_url` normalizes, so use it only when there is something to hide.
fn redact_url_words(word: &str) -> String {
    let start = word.find("http").unwrap_or(0);
    let (prefix, url) = word.split_at(start);
    let redacted = redact_url(url);
    if redacted.contains("***") || redacted.contains("REDACTED") {
        format!("{prefix}{redacted}")
    } else {
        word.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_secret_names() {
        for name in [
            "Authorization",
            "X-Api-Key",
            "OPENAI_API_KEY",
            "--token",
            "GITHUB_TOKEN",
            "Set-Cookie",
            "DB_PASSWORD",
            "Proxy-Authorization",
        ] {
            assert!(is_secret_name(name), "{name}");
        }
        for name in ["Content-Type", "PATH", "--model", "monkey", "AUTHOR"] {
            assert!(!is_secret_name(name), "{name}");
        }
    }

    #[test]
    fn redacts_urls() {
        for (url, expected) in [
            ("https://example.com/api", "https://example.com/api"),
            ("https://u:p@example.com/", "https://***:***@example.com/"),
            (
                "https://hooks.slack.com/services/T0/B0/xyz",
                "https://hooks.slack.com/services/***",
            ),
            (
                "https://discord.com/api/webhooks/123/abc",
                "https://discord.com/api/webhooks/***",
            ),
        ] {
            assert_eq!(redact_url(url), expected);
        }
        let query = redact_url("https://example.com/?page=1&token=abc");
        assert!(
            query.contains("page=1") && !query.contains("abc"),
            "{query}"
        );
    }

    #[test]
    fn redacts_commands_and_keeps_the_rest_verbatim() {
        for (command, expected) in [
            ("echo  'a  b' | wc", "echo  'a  b' | wc"),
            (
                "tool --token abc --x 1",
                "tool --token ***REDACTED*** --x 1",
            ),
            ("tool --api-key=abc", "tool --api-key=***REDACTED***"),
            (
                "KEY=1 API_KEY=abc run",
                "KEY=***REDACTED*** API_KEY=***REDACTED*** run",
            ),
            (
                "curl -H 'Authorization: Bearer abc' https://x.io",
                "curl -H 'Authorization: ***REDACTED*** ***REDACTED*** https://x.io",
            ),
            ("print token count", "print token count"),
            ("curl https://x.io/a?b=c", "curl https://x.io/a?b=c"),
        ] {
            assert_eq!(redact_command(command), expected);
        }
    }
}
