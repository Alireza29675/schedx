//! Hides likely secrets before anything is displayed.

/// Stands in for a hidden value.
pub const PLACEHOLDER: &str = "***REDACTED***";

/// Whole names that mean a secret.
const SECRET_NAMES: &[&str] = &[
    "auth",
    "credentials",
    "key",
    "pass",
    "pwd",
    "sig",
    "signature",
];

/// Endings that mean a secret, after a dash. (`PWD` alone is a directory in
/// a shell, but hiding it does no harm.)
const SECRET_ENDINGS: &[&str] = &["-key", "-pass", "-pwd", "-auth"];

/// Words that mean a secret wherever they occur in a name.
const SECRET_WORDS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "passphrase",
    "apikey",
    "api-key",
    "cookie",
    "authorization",
];

/// Services whose webhook URLs are secret as a whole, and what may be shown.
const SECRET_PATHS: &[(&str, &str)] = &[
    ("hooks.slack.com", "/services/"),
    ("discord.com", "/api/webhooks/"),
    ("discordapp.com", "/api/webhooks/"),
];

/// Does a header, variable, option, or query parameter name a secret?
pub fn is_secret_name(raw: &str) -> bool {
    let name = raw
        .trim()
        .trim_start_matches('-')
        .to_ascii_lowercase()
        .replace('_', "-");
    SECRET_NAMES.contains(&name.as_str())
        || SECRET_ENDINGS.iter().any(|end| name.ends_with(end))
        || SECRET_WORDS.iter().any(|word| name.contains(word))
}

/// The value as it may be shown, given what it is the value of.
pub fn redact_value(name: &str, value: &str) -> String {
    if is_secret_name(name) {
        PLACEHOLDER.to_string()
    } else {
        redact_command(value)
    }
}

/// Hide credentials in a URL: user info, secret query parameters, and the
/// path of webhook services where the path itself is the secret. All else
/// stays exactly as written.
pub fn redact_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let (user_info, host) = authority
        .rsplit_once('@')
        .map_or((None, authority), |(user, host)| (Some(user), host));

    let mut out = format!("{scheme}://");
    if user_info.is_some() {
        out.push_str(PLACEHOLDER);
        out.push('@');
    }
    out.push_str(host);
    for (service, shown) in SECRET_PATHS {
        if host.eq_ignore_ascii_case(service) && path.starts_with(shown) {
            return out + shown + PLACEHOLDER;
        }
    }
    for piece in path.split_inclusive(['?', '&', '#']) {
        let parameter = piece.trim_end_matches(['?', '&', '#']);
        match parameter.split_once('=') {
            Some((name, value)) if !value.is_empty() && is_secret_name(name) => {
                out.push_str(name);
                out.push('=');
                out.push_str(PLACEHOLDER);
                out.push_str(&piece[parameter.len()..]);
            }
            _ => out.push_str(piece),
        }
    }
    out
}

/// Hide secret arguments, leaving everything else exactly as written.
pub fn redact_command(command: &str) -> String {
    let mut redactor = Redactor::default();
    let mut out = String::with_capacity(command.len());
    for piece in split_words(command) {
        let word = piece.trim_end();
        if !word.is_empty() {
            out.push_str(&redactor.word(word));
        }
        out.push_str(&piece[word.len()..]);
    }
    out
}

/// Hide secret values in a list of arguments.
pub fn redact_args(args: &[String]) -> Vec<String> {
    let mut redactor = Redactor::default();
    args.iter().map(|arg| redactor.word(arg)).collect()
}

/// Split into words with the space that follows them, keeping quoted text
/// together. Joined, the pieces are the input again.
fn split_words(text: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut start = 0;
    let mut quote = None;
    let mut escaped = false;
    let mut in_space = false;
    for (i, c) in text.char_indices() {
        if in_space && !c.is_whitespace() {
            words.push(&text[start..i]);
            start = i;
        }
        in_space = false;
        match quote {
            _ if escaped => escaped = false,
            Some('\'') if c != '\'' => {}
            _ if c == '\\' => escaped = true,
            Some(open) if c == open => quote = None,
            None if c == '"' || c == '\'' => quote = Some(c),
            None => in_space = c.is_whitespace(),
            Some(_) => {}
        }
    }
    if quote.is_some() {
        // Not a command, but text with an apostrophe.
        return text.split_inclusive(char::is_whitespace).collect();
    }
    words.push(&text[start..]);
    words
}

/// What an earlier word says about the next one.
#[derive(Default, Clone, Copy, PartialEq)]
enum Expect {
    #[default]
    Anything,
    /// After `--token`.
    Secret,
    /// After `Authorization:` without quotes: `Bearer abc` or just `abc`.
    Authorization,
    /// After `-u`: `name:password`, though it may also be just a name.
    Login,
}

#[derive(Default)]
struct Redactor {
    next: Expect,
}

impl Redactor {
    /// Redact one word, which may be quoted.
    fn word(&mut self, raw: &str) -> String {
        let bare = raw.trim_matches(['"', '\'']);
        let is_option = bare.starts_with('-');
        match std::mem::take(&mut self.next) {
            Expect::Authorization if is_auth_scheme(bare) => {
                self.next = Expect::Secret;
                return raw.to_string();
            }
            Expect::Secret | Expect::Authorization if !is_option => {
                return PLACEHOLDER.to_string();
            }
            Expect::Login if bare.contains(':') => return PLACEHOLDER.to_string(),
            _ => {}
        }

        self.next = match bare.strip_suffix(':') {
            Some(name) if is_secret_name(name) => Expect::Authorization,
            _ if matches!(bare, "-u" | "--user") => Expect::Login,
            // A plain word such as `token` is an argument, not an option.
            _ if is_option && is_secret_name(bare) => Expect::Secret,
            _ => Expect::Anything,
        };
        raw.replacen(bare, &redact_text(bare), 1)
    }
}

fn is_auth_scheme(word: &str) -> bool {
    ["basic", "bearer", "digest", "token"]
        .iter()
        .any(|scheme| word.eq_ignore_ascii_case(scheme))
}

/// Redact the content of one word: `NAME=value`, `Name: value`, a URL, or a
/// whole command in quotes.
fn redact_text(text: &str) -> String {
    let separator = text.find(['=', ':']);
    if let Some((name, value)) = separator.map(|i| text.split_at(i)) {
        // The name in `-H'X-Token` or `;TOKEN` is what stands last.
        let start = name
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .map_or(0, |i| i + 1);
        let is_url = value.starts_with("://");
        let is_first = !name.contains(char::is_whitespace);
        let secret = value[1..].trim_start();
        if is_first && !is_url && is_secret_name(&name[start..]) && !secret.is_empty() {
            let shown = text.len() - secret.len();
            return format!("{}{PLACEHOLDER}", &text[..shown]);
        }
        if is_first && value.starts_with('=') {
            return format!("{name}={}", redact_text(&value[1..]));
        }
    }
    if text.contains(char::is_whitespace) {
        return redact_command(text);
    }
    let Some(scheme_end) = text.find("://") else {
        return text.to_string();
    };
    let start = text[..scheme_end]
        .rfind(|c: char| !(c.is_ascii_alphanumeric() || "+-.".contains(c)))
        .map_or(0, |i| i + 1);
    format!("{}{}", &text[..start], redact_url(&text[start..]))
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
            (
                "https://u:p@example.com/",
                "https://***REDACTED***@example.com/",
            ),
            (
                "mongodb://u:p@h1:27017,h2:27017/db",
                "mongodb://***REDACTED***@h1:27017,h2:27017/db",
            ),
            (
                "https://example.com/?page=1&token=abc#end",
                "https://example.com/?page=1&token=***REDACTED***#end",
            ),
            (
                "https://hooks.slack.com/services/T0/B0/xyz",
                "https://hooks.slack.com/services/***REDACTED***",
            ),
            (
                "https://discord.com/api/webhooks/123/abc",
                "https://discord.com/api/webhooks/***REDACTED***",
            ),
        ] {
            assert_eq!(redact_url(url), expected);
        }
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
                "curl -H 'Authorization: ***REDACTED***' https://x.io",
            ),
            (
                "curl -H 'Authorization: token abc' -H\"X-Api-Key:abc\" -u me:abc x.io",
                "curl -H 'Authorization: ***REDACTED***' -H\"X-Api-Key:***REDACTED***\" -u ***REDACTED*** x.io",
            ),
            (
                "tool --password 'my abc word' --verbose",
                "tool --password ***REDACTED*** --verbose",
            ),
            (
                "DATABASE_URL=postgres://bob:abc@db/x run --header=Cookie:abc",
                "DATABASE_URL=postgres://***REDACTED***@db/x run --header=Cookie:***REDACTED***",
            ),
            (
                "sh -c 'cd /x && curl -H \"Authorization: Bearer abc\" $URL'",
                "sh -c 'cd /x && curl -H \"Authorization: ***REDACTED***\" $URL'",
            ),
            (
                "echo Authorization: Bearer abc done",
                "echo Authorization: Bearer ***REDACTED*** done",
            ),
            ("echo it's --token abc", "echo it's --token ***REDACTED***"),
            (
                "echo 'the key: is here'",
                "echo 'the key: ***REDACTED*** here'",
            ),
            ("ls -la  # note: fine", "ls -la  # note: fine"),
            ("print token count", "print token count"),
            ("curl https://x.io/a?b=c", "curl https://x.io/a?b=c"),
        ] {
            assert_eq!(redact_command(command), expected);
        }
    }
}
