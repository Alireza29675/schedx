use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};

use super::service_file::TICK_SECONDS;
use super::{Backend, ServiceSpec, ServiceStatus, file_problems, home_or_default, run_tool};

const LABEL: &str = "com.schedx.dispatcher";

pub struct Launchd {
    plist: PathBuf,
}

impl Launchd {
    pub fn new() -> Result<Self> {
        let home = dirs::home_dir().context("could not determine home directory")?;
        Ok(Self {
            plist: home.join(format!("Library/LaunchAgents/{LABEL}.plist")),
        })
    }

    fn launchctl(&self, action: &str) -> Result<String> {
        run_tool("launchctl", &[action, "-w", &self.plist.to_string_lossy()])
    }
}

impl Backend for Launchd {
    fn name(&self) -> &'static str {
        "launchd"
    }

    fn install(&self, spec: &ServiceSpec) -> Result<Vec<String>> {
        if let Some(dir) = self.plist.parent() {
            fs::create_dir_all(dir)
                .with_context(|| format!("failed to create {}", dir.display()))?;
        }
        // Fails when it is not loaded, which is fine.
        self.launchctl("unload").ok();
        fs::write(&self.plist, plist(spec))
            .with_context(|| format!("failed to write {}", self.plist.display()))?;
        self.launchctl("load")?;
        Ok(Vec::new())
    }

    fn uninstall(&self) -> Result<()> {
        if self.plist.exists() {
            self.launchctl("unload").ok();
            fs::remove_file(&self.plist)
                .with_context(|| format!("failed to remove {}", self.plist.display()))?;
        }
        Ok(())
    }

    fn status(&self) -> ServiceStatus {
        let Ok(content) = fs::read_to_string(&self.plist) else {
            return ServiceStatus::default();
        };
        let exe = string_after(&content, "ProgramArguments");
        let mut problems = file_problems(&content, exe.map(PathBuf::from).as_ref());
        let active = run_tool("launchctl", &["list", LABEL]).is_ok();
        if !active {
            problems.push("the launch agent is not loaded".to_string());
        }
        ServiceStatus {
            installed: true,
            active,
            home: home_or_default(string_after(&content, "SCHEDX_HOME")),
            path: string_after(&content, "PATH"),
            problems,
        }
    }
}

fn plist(spec: &ServiceSpec) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe}</string>
        <string>_dispatch</string>
        <string>--source</string>
        <string>launchd</string>
        <string>--keep-for</string>
        <string>{TICK_SECONDS}</string>
    </array>
    <key>StartInterval</key>
    <integer>60</integer>
    <key>RunAtLoad</key>
    <true/>
    <key>AbandonProcessGroup</key>
    <true/>
    <key>StandardErrorPath</key>
    <string>{log}</string>
    <key>EnvironmentVariables</key>
    <dict>
        <key>PATH</key>
        <string>{path}</string>
        <key>SCHEDX_HOME</key>
        <string>{home}</string>
    </dict>
</dict>
</plist>
"#,
        exe = escape(&spec.exe.to_string_lossy()),
        log = escape(&spec.home.join("schedx.log").to_string_lossy()),
        path = escape(&spec.path),
        home = escape(&spec.home.to_string_lossy()),
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn unescape(text: &str) -> String {
    text.replace("&gt;", ">")
        .replace("&lt;", "<")
        .replace("&amp;", "&")
}

/// The first string value after a key of our own plist.
fn string_after(plist: &str, key: &str) -> Option<String> {
    let rest = plist.split_once(&format!("<key>{key}</key>"))?.1;
    let value = rest.split_once("<string>")?.1.split_once("</string>")?.0;
    Some(unescape(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_survives_odd_paths() {
        let spec = ServiceSpec {
            exe: PathBuf::from("/A & B/<x>/schedx"),
            home: PathBuf::from("/Users/a&b/.schedx"),
            path: "/usr/bin:/bin".to_string(),
        };
        let content = plist(&spec);
        assert!(content.contains("<string>/A &amp; B/&lt;x&gt;/schedx</string>"));
        assert_eq!(
            string_after(&content, "ProgramArguments").as_deref(),
            Some("/A & B/<x>/schedx")
        );
        assert_eq!(
            string_after(&content, "SCHEDX_HOME").as_deref(),
            Some("/Users/a&b/.schedx")
        );
    }
}
