use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};

use super::service_file::TICK_SECONDS;
use super::{Backend, ServiceSpec, ServiceStatus, file_problems, home_or_default, run_tool};

const SERVICE: &str = "schedx-dispatch.service";
const TIMER: &str = "schedx-dispatch.timer";

const TIMER_UNIT: &str = "\
[Unit]
Description=schedx scheduler tick, every minute

[Timer]
OnCalendar=*-*-* *:*:00
AccuracySec=1s
Persistent=true

[Install]
WantedBy=timers.target
";

pub struct Systemd {
    unit_dir: PathBuf,
}

/// Is there a user service manager to talk to? Having the binary is not
/// enough: containers and some SSH sessions have no user bus.
pub fn is_available() -> bool {
    cfg!(target_os = "linux") && run_tool("systemctl", &["--user", "show-environment"]).is_ok()
}

impl Systemd {
    pub fn new() -> Result<Self> {
        let config = dirs::config_dir().context("could not determine config directory")?;
        Ok(Self {
            unit_dir: config.join("systemd/user"),
        })
    }

    fn write_units(&self, spec: &ServiceSpec) -> Result<()> {
        fs::create_dir_all(&self.unit_dir)
            .with_context(|| format!("failed to create {}", self.unit_dir.display()))?;
        for (name, content) in [
            (SERVICE, service_unit(spec)),
            (TIMER, TIMER_UNIT.to_string()),
        ] {
            fs::write(self.unit_dir.join(name), content)
                .with_context(|| format!("failed to write {name}"))?;
        }
        Ok(())
    }
}

impl Backend for Systemd {
    fn name(&self) -> &'static str {
        "systemd"
    }

    fn install(&self, spec: &ServiceSpec) -> Result<Vec<String>> {
        self.write_units(spec)?;
        run_tool("systemctl", &["--user", "daemon-reload"])?;
        run_tool("systemctl", &["--user", "enable", TIMER])?;
        run_tool("systemctl", &["--user", "restart", TIMER])?;

        if lingers() {
            return Ok(Vec::new());
        }
        let user = user_name();
        Ok(vec![
            match run_tool("loginctl", &["enable-linger", &user]) {
                Ok(_) => {
                    "Enabled lingering, so that jobs also run while you are logged out.".to_string()
                }
                Err(_) => linger_problem(),
            },
        ])
    }

    fn uninstall(&self) -> Result<()> {
        // Fails when the timer does not exist, which is the goal anyway.
        run_tool("systemctl", &["--user", "disable", "--now", TIMER]).ok();
        for name in [SERVICE, TIMER] {
            let path = self.unit_dir.join(name);
            if path.exists() {
                fs::remove_file(&path)
                    .with_context(|| format!("failed to remove {}", path.display()))?;
            }
        }
        run_tool("systemctl", &["--user", "daemon-reload"])?;
        Ok(())
    }

    fn status(&self) -> ServiceStatus {
        let Ok(unit) = fs::read_to_string(self.unit_dir.join(SERVICE)) else {
            return ServiceStatus::default();
        };
        let exe = setting(&unit, "ExecStart=").and_then(|line| first_word(&line));
        let mut problems = file_problems(&unit, exe.map(PathBuf::from).as_ref());
        // Exits with an error when the timer is not active.
        let active = run_tool("systemctl", &["--user", "is-active", TIMER]).is_ok();
        if !active {
            problems.push("the timer is not active".to_string());
        }
        if !lingers() {
            problems.push(linger_problem());
        }
        ServiceStatus {
            installed: true,
            active,
            home: home_or_default(variable(&unit, "SCHEDX_HOME")),
            path: variable(&unit, "PATH"),
            problems,
        }
    }
}

fn service_unit(spec: &ServiceSpec) -> String {
    let exe = spec.exe.to_string_lossy();
    let home = spec.home.to_string_lossy();
    // KillMode=process: jobs outlive the tick that started them.
    format!(
        "\
[Unit]
Description=schedx scheduler tick

[Service]
Type=oneshot
ExecStart={exe} _dispatch --source systemd --keep-for {TICK_SECONDS}
Environment={path}
Environment={home}
KillMode=process
",
        // `$` introduces variables in ExecStart, though not in Environment.
        exe = quote(&exe).replace('$', "$$"),
        path = quote(&format!("PATH={}", spec.path)),
        home = quote(&format!("SCHEDX_HOME={home}")),
    )
}

/// Quote a word for a unit file; `%` introduces specifiers there.
fn quote(word: &str) -> String {
    let escaped = word
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{escaped}\"")
}

fn unescape(word: &str) -> String {
    word.replace("%%", "%")
        .replace("\\\"", "\"")
        .replace("\\\\", "\\")
}

fn setting(unit: &str, prefix: &str) -> Option<String> {
    unit.lines()
        .find_map(|line| line.strip_prefix(prefix))
        .map(str::to_string)
}

/// The value of a variable that the unit sets.
fn variable(unit: &str, name: &str) -> Option<String> {
    let value = setting(unit, &format!("Environment=\"{name}="))?;
    Some(unescape(value.strip_suffix('"')?))
}

/// The program of an `ExecStart` line, quoted or (older versions) bare.
fn first_word(line: &str) -> Option<String> {
    match line.strip_prefix('"') {
        Some(rest) => Some(unescape(&rest[..rest.find("\" ")?]).replace("$$", "$")),
        None => line.split(' ').next().map(str::to_string),
    }
}

/// Without lingering, systemd stops a user's services at logout.
fn lingers() -> bool {
    PathBuf::from("/var/lib/systemd/linger")
        .join(user_name())
        .exists()
}

fn linger_problem() -> String {
    format!(
        "jobs stop when you log out and wait for your next login; to change that: \
         sudo loginctl enable-linger {}",
        user_name()
    )
}

fn user_name() -> String {
    ["USER", "LOGNAME"]
        .iter()
        .find_map(|key| std::env::var(key).ok())
        .filter(|name| !name.is_empty())
        .or_else(|| run_tool("id", &["-un"]).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unit_survives_odd_paths() {
        let spec = ServiceSpec {
            exe: PathBuf::from("/my apps/100%/$x/schedx"),
            home: PathBuf::from("/data \"q\"/schedx"),
            path: "/a b:/usr/bin".to_string(),
        };
        let unit = service_unit(&spec);
        assert!(unit.contains(r#"ExecStart="/my apps/100%%/$$x/schedx" _dispatch"#));
        assert!(unit.contains("Environment=\"PATH=/a b:/usr/bin\"\n"));

        let exec = setting(&unit, "ExecStart=").unwrap();
        assert_eq!(first_word(&exec).unwrap(), "/my apps/100%/$x/schedx");
        assert_eq!(
            variable(&unit, "SCHEDX_HOME").as_deref(),
            Some("/data \"q\"/schedx")
        );
    }
}
