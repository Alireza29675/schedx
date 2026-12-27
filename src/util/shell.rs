//! Notices commands that only work in a shell. Without `--shell`, a command
//! is split into arguments and started directly, so `a | b` would silently
//! pass `|` and `b` to `a`.

const SHELL_ONLY_WORDS: &[&str] = &[
    ".", "alias", "cd", "eval", "export", "for", "if", "set", "source", "ulimit", "umask", "unset",
    "until", "while",
];

/// The first piece of shell syntax in `command`, if any.
pub fn find_shell_syntax(command: &str) -> Option<String> {
    let first = command.split_whitespace().next()?;
    if SHELL_ONLY_WORDS.contains(&first) || is_assignment(first) {
        return Some(first.to_string());
    }
    scan(command)
}

/// `NAME=value` in front of a command.
fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn scan(command: &str) -> Option<String> {
    let chars: Vec<char> = command.chars().collect();
    let mut in_double_quotes = false;
    let mut word_start = 0;
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        let ends_word = next.is_none_or(char::is_whitespace);
        match c {
            '\\' => i += 1,
            '"' => in_double_quotes = !in_double_quotes,
            '`' => return Some("`".to_string()),
            '$' if next.is_some_and(|n| n.is_alphabetic() || matches!(n, '_' | '(' | '{')) => {
                let name: String = chars[i + 1..]
                    .iter()
                    .take_while(|c| c.is_alphanumeric() || **c == '_')
                    .collect();
                return Some(match next {
                    Some(open @ ('(' | '{')) => format!("${open}"),
                    _ => format!("${name}"),
                });
            }
            _ if in_double_quotes => {}
            '\'' => {
                // Everything up to the closing quote is literal.
                i += chars[i + 1..].iter().position(|c| *c == '\'')? + 1;
            }
            '|' | '<' | '>' => return Some(c.to_string()),
            '&' if next == Some('&') => return Some("&&".to_string()),
            '&' if ends_word && word_start == i => return Some("&".to_string()),
            ';' if ends_word => return Some(";".to_string()),
            '~' if word_start == i && (ends_word || next == Some('/')) => {
                return Some("~".to_string());
            }
            '*' if !is_url(&chars[word_start..i]) => return Some("*".to_string()),
            _ if c.is_whitespace() => word_start = i + 1,
            _ => {}
        }
        i += 1;
    }
    None
}

fn is_url(word: &[char]) -> bool {
    word.windows(3).any(|w| w == [':', '/', '/'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notices_syntax_that_needs_a_shell() {
        for (command, expected) in [
            ("df -h | mail me", "|"),
            ("echo hi > out.txt", ">"),
            ("a && b", "&&"),
            ("a; b", ";"),
            ("sleep 5 &", "&"),
            ("echo $HOME", "$HOME"),
            ("echo \"$(date)\"", "$("),
            ("echo `date`", "`"),
            ("~/backup.sh", "~"),
            ("rm /tmp/*.log", "*"),
            ("cd /srv", "cd"),
            ("FOO=1 make", "FOO=1"),
        ] {
            assert_eq!(
                find_shell_syntax(command).as_deref(),
                Some(expected),
                "{command}"
            );
        }
    }

    #[test]
    fn leaves_plain_commands_alone() {
        for command in [
            "echo hello world",
            "echo 'a | b > $HOME'",
            "echo \"a | b\"",
            "curl https://example.com/?a=1&b=*",
            "find . -name '*.log' -exec rm {} \\;",
            "grep 'foo$' file",
            "/opt/my~tool --x=y",
            "echo it costs 5$",
            "",
        ] {
            assert_eq!(find_shell_syntax(command), None, "{command}");
        }
    }
}
