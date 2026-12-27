pub mod table;
pub mod text;
pub mod time;
pub mod view;

use std::io::Write;

use anyhow::Result;
use serde::Serialize;

/// Print a result as JSON or as text, whichever was asked for.
pub fn emit(json: bool, value: &impl Serialize, text: impl FnOnce() -> String) -> Result<()> {
    let output = if json {
        serde_json::to_string_pretty(value)?
    } else {
        text()
    };
    print_line(&output)
}

/// Like `println!`, but returns an error instead of panicking when the
/// reader has gone, as in `schedx list | head`.
pub fn print_line(text: &str) -> Result<()> {
    writeln!(std::io::stdout(), "{text}")?;
    Ok(())
}
