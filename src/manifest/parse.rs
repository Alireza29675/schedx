//! yaml -> [`Manifest`] parsing, normalization, and validation.
//!
//! Job properties go through the same `JobInput` as `schedx add` and the
//! dashboard, so all three accept and refuse the same things.

use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;
use std::path::Path;

use serde::Deserialize;
use serde::de::{Deserializer, Error as _, MapAccess, Visitor};

use crate::error::{self, Kind};
use crate::manifest::{Manifest, env};
use crate::model::action::HttpMethod;
use crate::model::spec::JobSpec;
use crate::ops::job_input::{JobInput, resolve_dir};
use crate::schedule::duration;

/// One validation problem, located by `context` (e.g. `jobs.backup-home`
/// or `manifest`).
#[derive(Debug, Clone, PartialEq)]
pub struct ManifestIssue {
    pub kind: Kind,
    pub context: String,
    pub message: String,
}

impl ManifestIssue {
    pub(crate) fn new(context: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: Kind::Usage,
            context: context.into(),
            message: message.into(),
        }
    }

    pub(crate) fn from_error(context: impl Into<String>, error: &anyhow::Error) -> Self {
        Self {
            kind: error::kind_of(error),
            context: context.into(),
            message: format!("{error:#}"),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    name: Option<String>,
    defaults: Option<RawDefaults>,
    jobs: UniqueMap<RawJob>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDefaults {
    timeout: Option<RawDuration>,
    tags: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawJob {
    schedule: String,
    run: Option<String>,
    prompt: Option<String>,
    webhook: Option<String>,
    shell: Option<bool>,
    workdir: Option<String>,
    agent: Option<String>,
    method: Option<String>,
    headers: Option<UniqueMap<String>>,
    body: Option<String>,
    timeout: Option<RawDuration>,
    tags: Option<Vec<String>>,
    env: Option<UniqueMap<String>>,
    retries: Option<u32>,
    retry_delay: Option<RawDuration>,
    paused: Option<bool>,
    on_failure: Option<String>,
    on_failure_shell: Option<bool>,
}

/// A map that refuses to have a key twice; by default the last one would win
/// and the others vanish without a word.
#[derive(Debug)]
struct UniqueMap<V>(BTreeMap<String, V>);

impl<'de, V: Deserialize<'de>> Deserialize<'de> for UniqueMap<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Entries<V>(PhantomData<V>);

        impl<'de, V: Deserialize<'de>> Visitor<'de> for Entries<V> {
            type Value = UniqueMap<V>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a map")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Self::Value, A::Error> {
                let mut map = BTreeMap::new();
                while let Some((key, value)) = entries.next_entry::<String, V>()? {
                    if map.contains_key(&key) {
                        return Err(A::Error::custom(format!("'{key}' occurs twice")));
                    }
                    map.insert(key, value);
                }
                Ok(UniqueMap(map))
            }
        }

        deserializer.deserialize_map(Entries(PhantomData))
    }
}

/// A duration: plain seconds (`90`) or text (`1h30m`).
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum RawDuration {
    Seconds(u64),
    Text(String),
}

impl RawDuration {
    fn seconds(&self) -> Result<u64, String> {
        match self {
            Self::Seconds(n) => duration::parse_flag(&n.to_string()),
            Self::Text(text) => duration::parse_flag(text),
        }
    }
}

/// Load, expand, and validate a manifest file.
///
/// Issues are collected across all jobs rather than stopping at the
/// first failure.
pub fn load_manifest(
    path: &Path,
    lookup: &dyn Fn(&str) -> Option<String>,
    allow_http: bool,
) -> Result<Manifest, Vec<ManifestIssue>> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        vec![ManifestIssue::new(
            "manifest",
            format!("failed to read {}: {e}", path.display()),
        )]
    })?;
    let canonical = path.canonicalize().map_err(|e| {
        vec![ManifestIssue::new(
            "manifest",
            format!("failed to resolve {}: {e}", path.display()),
        )]
    })?;

    let raw: RawManifest = serde_norway::from_str(&text)
        .map_err(|e| vec![ManifestIssue::new("manifest", e.to_string())])?;

    let mut issues = Vec::new();
    let name = resolve_name(raw.name.as_deref(), &canonical, &mut issues);

    let base = canonical.parent().unwrap_or(Path::new("/"));
    let builder = JobBuilder {
        defaults: raw.defaults.unwrap_or_default(),
        lookup,
        base,
        allow_http,
    };

    let mut jobs = BTreeMap::new();
    for (job_name, raw_job) in raw.jobs.0 {
        let context = format!("jobs.{job_name}");
        if !is_valid_manifest_name(&job_name) {
            issues.push(ManifestIssue::new(
                context,
                format!(
                    "invalid job name '{job_name}': must match [A-Za-z0-9][A-Za-z0-9._-]{{0,63}}"
                ),
            ));
            continue;
        }
        match builder.build(raw_job) {
            Ok(spec) => {
                jobs.insert(job_name, spec);
            }
            Err(errors) => issues.extend(
                errors
                    .iter()
                    .map(|error| ManifestIssue::from_error(&context, error)),
            ),
        }
    }

    if issues.is_empty() {
        Ok(Manifest {
            name,
            path: canonical,
            jobs,
        })
    } else {
        Err(issues)
    }
}

/// Resolve the manifest name: explicit `name:` (strictly validated) or
/// derived from the yaml's parent directory, sanitized. The name becomes
/// a state filename later, hence the strictness.
fn resolve_name(
    explicit: Option<&str>,
    canonical: &Path,
    issues: &mut Vec<ManifestIssue>,
) -> String {
    if let Some(name) = explicit {
        if is_valid_manifest_name(name) {
            return name.to_string();
        }
        issues.push(ManifestIssue::new(
            "manifest",
            format!("invalid manifest name '{name}': must match [A-Za-z0-9][A-Za-z0-9._-]{{0,63}}"),
        ));
        return String::new();
    }

    let sanitized = derive_name_from_dir(canonical);
    if sanitized.is_empty() {
        issues.push(ManifestIssue::new(
            "manifest",
            "cannot derive a manifest name from the file's directory; set 'name:' explicitly",
        ));
    }
    sanitized
}

/// Sanitize a manifest file's parent directory name into a manifest name.
/// Same shape as the explicit-name rule: leading char must be alphanumeric
/// (no hidden state files from `.config`, no flag-lookalikes from `-foo`),
/// capped at 64. Empty result = underivable. Shared with `down`.
pub fn derive_name_from_dir(manifest_path: &Path) -> String {
    let dir_name = manifest_path
        .parent()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    dir_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .skip_while(|c| !c.is_ascii_alphanumeric())
        .take(64)
        .collect()
}

/// `^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$` — manifest AND job names. Names
/// become filenames and appear in classified error messages, so the
/// grammar deliberately excludes path separators, spaces, and control
/// characters.
pub(crate) fn is_valid_manifest_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_alphanumeric()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Turns the jobs of one manifest into specs.
struct JobBuilder<'a> {
    defaults: RawDefaults,
    lookup: &'a dyn Fn(&str) -> Option<String>,
    /// The manifest's directory: where its jobs run, unless they say otherwise.
    base: &'a Path,
    allow_http: bool,
}

impl JobBuilder<'_> {
    /// Expand, apply defaults, and validate one job.
    ///
    /// The schedule itself is deliberately not validated here: the past date
    /// of a completed one-shot must not brick an otherwise unchanged
    /// manifest. The plan stage checks the schedules it will write.
    fn build(&self, raw: RawJob) -> Result<JobSpec, Vec<anyhow::Error>> {
        // `${VAR}` works in every value, but not in keys.
        let mut expander = Expander {
            lookup: self.lookup,
            issues: Vec::new(),
        };
        let mut text = |value: Option<String>| value.map(|v| expander.expand(&v));

        let runs_locally = raw.webhook.is_none();
        let mut input = JobInput {
            schedule: text(Some(raw.schedule)),
            command: text(raw.run),
            shell: raw.shell,
            prompt: text(raw.prompt),
            agent: text(raw.agent),
            workdir: text(raw.workdir),
            url: text(raw.webhook),
            body: text(raw.body),
            on_failure: text(raw.on_failure),
            on_failure_shell: raw.on_failure_shell,
            retries: raw.retries,
            ..JobInput::default()
        };
        let method = text(raw.method);
        input.headers = raw.headers.map(|headers| expander.expand_values(headers.0));
        input.env = raw
            .env
            .map(|vars| expander.expand_values(vars.0).into_iter().collect());
        input.tags = raw
            .tags
            .or_else(|| self.defaults.tags.clone())
            .map(|tags| tags.iter().map(|tag| expander.expand(tag)).collect());
        let mut issues = expander.issues;

        // A bare `workdir:` means the default as well, never "clear it".
        input.workdir = match input.workdir {
            Some(dir) => Some(resolve_dir(&dir, self.base)),
            None => runs_locally.then(|| self.base.to_path_buf()),
        }
        .map(|dir| dir.to_string_lossy().into_owned());

        let timeout = raw.timeout.or_else(|| self.defaults.timeout.clone());
        input.timeout_seconds = parse_field("timeout", timeout, &mut issues);
        input.retry_delay_seconds = parse_field("retry_delay", raw.retry_delay, &mut issues);
        input.method =
            method.and_then(|m| m.parse::<HttpMethod>().map_err(|e| issues.push(e)).ok());
        if !issues.is_empty() {
            return Err(issues
                .into_iter()
                .map(|message| error::new(Kind::Usage, message))
                .collect());
        }

        let mut spec = input.into_spec(self.allow_http).map_err(|e| vec![e])?;
        spec.paused = raw.paused;
        Ok(spec)
    }
}

fn parse_field(name: &str, value: Option<RawDuration>, issues: &mut Vec<String>) -> Option<u64> {
    value?
        .seconds()
        .map_err(|e| issues.push(format!("{name}: {e}")))
        .ok()
}

/// Replaces `${VAR}` and collects what could not be replaced.
struct Expander<'a> {
    lookup: &'a dyn Fn(&str) -> Option<String>,
    issues: Vec<String>,
}

impl Expander<'_> {
    /// On failure the result is a stand-in that must not be used.
    fn expand(&mut self, value: &str) -> String {
        env::expand(value, self.lookup).unwrap_or_else(|e| {
            self.issues.push(if env::is_var_name(&e) {
                format!("undefined environment variable '{e}'")
            } else {
                e
            });
            String::new()
        })
    }

    fn expand_values(&mut self, map: BTreeMap<String, String>) -> Vec<(String, String)> {
        map.into_iter()
            .map(|(key, value)| (key, self.expand(&value)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::model::action::{Action, HttpMethod};

    fn no_env(_: &str) -> Option<String> {
        None
    }

    fn test_env(name: &str) -> Option<String> {
        match name {
            "TOKEN" => Some("s3cr3t".to_string()),
            "TARGET" => Some("/backups".to_string()),
            "ENV" => Some("prod".to_string()),
            _ => None,
        }
    }

    fn write_manifest(dir: &Path, yaml: &str) -> PathBuf {
        let path = dir.join("schedx.yaml");
        std::fs::write(&path, yaml).unwrap();
        path
    }

    #[test]
    fn happy_path_all_three_action_kinds() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_manifest(
            dir.path(),
            r#"
name: demo
jobs:
  backup:
    schedule: every 1h
    run: rsync -a /src ${TARGET}
    shell: true
    workdir: /tmp
    on_failure: notify-send failed
    on_failure_shell: true
  remind:
    schedule: every 30m
    prompt: check the inbox
    agent: claude
    paused: true
  notify:
    schedule: 0 9 * * 1-5
    webhook: https://example.com/hook
    headers:
      x-token: Bearer ${TOKEN}
      a-key: one
    body: '{"env":"${ENV}"}'
    timeout: 60
    tags: [reporting]
"#,
        );

        let manifest = load_manifest(&path, &test_env, false).unwrap();
        assert_eq!(manifest.name, "demo");
        assert_eq!(manifest.path, path.canonicalize().unwrap());
        assert_eq!(manifest.jobs.len(), 3);

        let backup = Action::Run {
            command: "rsync -a /src /backups".to_string(),
            shell: true,
            workdir: Some("/tmp".to_string()),
        };
        assert_eq!(
            manifest.jobs["backup"],
            JobSpec {
                on_failure: Some("notify-send failed".to_string()),
                on_failure_shell: true,
                ..JobSpec::new("every 1h", backup)
            }
        );

        // Local jobs run in the manifest's directory by default.
        let base = dir.path().canonicalize().unwrap();
        let remind = Action::Prompt {
            text: "check the inbox".to_string(),
            agent: Some("claude".to_string()),
            workdir: Some(base.to_string_lossy().into_owned()),
        };
        assert_eq!(
            manifest.jobs["remind"],
            JobSpec {
                paused: Some(true),
                ..JobSpec::new("every 30m", remind)
            }
        );

        // Headers come out sorted; the method defaults to POST.
        let notify = Action::Webhook {
            url: "https://example.com/hook".to_string(),
            method: HttpMethod::Post,
            headers: vec![
                ("a-key".to_string(), "one".to_string()),
                ("x-token".to_string(), "Bearer s3cr3t".to_string()),
            ],
            body: Some(r#"{"env":"prod"}"#.to_string()),
        };
        assert_eq!(
            manifest.jobs["notify"],
            JobSpec {
                timeout_seconds: Some(60),
                tags: vec!["reporting".to_string()],
                ..JobSpec::new("0 9 * * 1-5", notify)
            }
        );
    }

    #[test]
    fn durations_env_and_retries() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_manifest(
            dir.path(),
            "
name: x
jobs:
  j1:
    schedule: every 1h
    run: ./task
    workdir: sub
    timeout: 1h30m
    env: { LEVEL: '${ENV}' }
    retries: 3
    retry_delay: 10s
",
        );

        let manifest = load_manifest(&path, &test_env, false).unwrap();
        let spec = &manifest.jobs["j1"];
        assert_eq!(spec.timeout_seconds, Some(5_400));
        assert_eq!(spec.env["LEVEL"], "prod");
        assert_eq!((spec.retries, spec.retry_delay_seconds), (3, 10));
        let base = dir.path().canonicalize().unwrap();
        assert_eq!(spec.action.workdir(), base.join("sub").to_str());
    }

    #[test]
    fn defaults_fill_if_absent_and_job_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_manifest(
            dir.path(),
            "
name: defs
defaults:
  timeout: 120
  tags: [team, nightly]
jobs:
  inherit:
    schedule: every 1h
    run: echo hi
  override:
    schedule: every 2h
    run: echo bye
    timeout: 30
    tags: [own]
",
        );

        let manifest = load_manifest(&path, &no_env, false).unwrap();
        assert_eq!(manifest.jobs["inherit"].timeout_seconds, Some(120));
        assert_eq!(manifest.jobs["inherit"].tags, vec!["team", "nightly"]);
        assert_eq!(manifest.jobs["override"].timeout_seconds, Some(30));
        assert_eq!(manifest.jobs["override"].tags, vec!["own"]);
    }

    #[test]
    fn unknown_top_level_key_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_manifest(dir.path(), "name: x\nbogus: 1\njobs: {}\n");

        let issues = load_manifest(&path, &no_env, false).unwrap_err();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].context, "manifest");
        assert!(
            issues[0].message.contains("unknown field"),
            "got: {}",
            issues[0].message
        );
        assert!(
            issues[0].message.contains("bogus"),
            "got: {}",
            issues[0].message
        );
    }

    #[test]
    fn unknown_job_key_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_manifest(
            dir.path(),
            "
name: x
jobs:
  j1:
    schedule: every 1h
    run: echo hi
    interval: 5m
",
        );

        let issues = load_manifest(&path, &no_env, false).unwrap_err();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].context, "manifest");
        assert!(
            issues[0].message.contains("unknown field"),
            "got: {}",
            issues[0].message
        );
        assert!(
            issues[0].message.contains("interval"),
            "got: {}",
            issues[0].message
        );
    }

    #[test]
    fn two_actions_is_an_issue() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_manifest(
            dir.path(),
            "
name: x
jobs:
  j1:
    schedule: every 1h
    run: echo hi
    prompt: also this
",
        );

        let issues = load_manifest(&path, &no_env, false).unwrap_err();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].context, "jobs.j1");
        assert!(issues[0].message.contains("Exactly one action"));
    }

    #[test]
    fn agent_without_prompt_is_an_issue() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_manifest(
            dir.path(),
            "
name: x
jobs:
  j1:
    schedule: every 1h
    run: echo hi
    agent: claude
",
        );

        let issues = load_manifest(&path, &no_env, false).unwrap_err();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].context, "jobs.j1");
        assert!(
            issues[0]
                .message
                .contains("'agent' cannot be used with a run job")
        );
    }

    #[test]
    fn method_without_webhook_is_an_issue() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_manifest(
            dir.path(),
            "
name: x
jobs:
  j1:
    schedule: every 1h
    run: echo hi
    method: GET
",
        );

        let issues = load_manifest(&path, &no_env, false).unwrap_err();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].context, "jobs.j1");
        assert!(
            issues[0]
                .message
                .contains("'method' cannot be used with a run job")
        );
    }

    #[test]
    fn missing_env_var_is_an_issue() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_manifest(
            dir.path(),
            "
name: x
jobs:
  broken:
    schedule: every 1h
    run: echo ${MISSING_VAR}
",
        );

        let issues = load_manifest(&path, &no_env, false).unwrap_err();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].context, "jobs.broken");
        assert_eq!(
            issues[0].message,
            "undefined environment variable 'MISSING_VAR'"
        );
    }

    #[test]
    fn issues_collected_across_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_manifest(
            dir.path(),
            "
name: x
jobs:
  bad-env:
    schedule: every 1h
    run: echo ${NOPE}
  two-actions:
    schedule: every 1h
    run: echo hi
    prompt: also this
",
        );

        let issues = load_manifest(&path, &no_env, false).unwrap_err();
        assert_eq!(issues.len(), 2);
        assert!(issues.iter().any(|i| i.context == "jobs.bad-env"));
        assert!(issues.iter().any(|i| i.context == "jobs.two-actions"));
    }

    #[test]
    fn dollar_brace_escape_reaches_command_literally() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_manifest(
            dir.path(),
            "
name: x
jobs:
  j1:
    schedule: every 1h
    run: 'echo $${HOME}'
    shell: true
",
        );

        let manifest = load_manifest(&path, &no_env, false).unwrap();
        match &manifest.jobs["j1"].action {
            Action::Run { command, .. } => assert_eq!(command, "echo ${HOME}"),
            other => panic!("expected run action, got {other:?}"),
        }
    }

    #[test]
    fn invalid_schedule_is_accepted_at_parse_time() {
        // Schedule parseability is validated at PLAN time, only for jobs
        // being created/updated — a completed one-shot's past date must
        // not brick an unchanged manifest. See plan-stage tests.
        let dir = tempfile::tempdir().unwrap();
        let path = write_manifest(
            dir.path(),
            "
name: x
jobs:
  j1:
    schedule: whenever
    run: echo hi
",
        );

        let manifest = load_manifest(&path, &no_env, false).unwrap();
        assert_eq!(manifest.jobs["j1"].schedule_input, "whenever");
    }

    #[test]
    fn invalid_explicit_manifest_name_is_an_issue() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_manifest(
            dir.path(),
            "
name: 'bad name!'
jobs:
  j1:
    schedule: every 1h
    run: echo hi
",
        );

        let issues = load_manifest(&path, &no_env, false).unwrap_err();
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].context, "manifest");
        assert!(
            issues[0]
                .message
                .contains("invalid manifest name 'bad name!'"),
            "got: {}",
            issues[0].message
        );
    }

    #[test]
    fn manifest_name_derived_from_directory_is_sanitized() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("My App!");
        std::fs::create_dir(&project).unwrap();
        let path = write_manifest(
            &project,
            "
jobs:
  j1:
    schedule: every 1h
    run: echo hi
",
        );

        let manifest = load_manifest(&path, &no_env, false).unwrap();
        assert_eq!(manifest.name, "My-App-");
    }

    #[test]
    fn derived_name_strips_leading_non_alphanumerics() {
        // `.config` must not derive a hidden state filename, and `-foo`
        // must not derive a flag-lookalike — same leading-char rule as
        // explicit names.
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join(".config");
        std::fs::create_dir(&project).unwrap();
        let path = write_manifest(
            &project,
            "
jobs:
  j1:
    schedule: every 1h
    run: echo hi
",
        );

        let manifest = load_manifest(&path, &no_env, false).unwrap();
        assert_eq!(manifest.name, "config");
    }
}
