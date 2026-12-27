//! The JSON API. Like the CLI commands, each route reads its input, calls
//! `ops`, and returns a view.

use std::path::Path;

use anyhow::{Context as _, Result};
use chrono::Utc;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use super::activity::{self, Range};
use super::auth::Auth;
use super::history_cache::HistoryCache;
use crate::backend;
use crate::engine::logger;
use crate::fail;
use crate::model::config::AgentProfile;
use crate::model::job::Job;
use crate::model::run_record::RunRecord;
use crate::ops::job_input::JobInput;
use crate::ops::manifests::{self, Target};
use crate::ops::{agents, health, jobs, overview, runs, settings};
use crate::output::view::{JobView, RunView};
use crate::store::{history, paths, running, state};

const DEFAULT_PAGE: usize = 50;
const MAX_PAGE: usize = 500;
/// A log is shown from this far before its end, and in pieces of this size.
const LOG_PIECE_BYTES: u64 = 256 * 1024;
const PREVIEW_COUNT: usize = 5;

/// What the server knows between requests.
pub struct Context {
    pub auth: Auth,
    pub history: HistoryCache,
    pub read_only: bool,
}

pub struct ApiRequest<'a> {
    method: &'a str,
    /// Decoded parts of the path after `/api/`.
    path: Vec<String>,
    query: Vec<(String, String)>,
    body: &'a [u8],
}

impl<'a> ApiRequest<'a> {
    pub fn new(method: &'a str, url: &str, body: &'a [u8]) -> Result<Self> {
        let url = url::Url::parse("http://localhost")
            .and_then(|base| base.join(url))
            .context("invalid URL")?;
        let decode = |part: &str| {
            // Decodes percent signs like a form field, in which + is a space.
            let escaped = format!("v={}", part.replace('+', "%2B").replace('&', "%26"));
            url::form_urlencoded::parse(escaped.as_bytes())
                .next()
                .map_or_else(String::new, |(_, value)| value.into_owned())
        };
        Ok(Self {
            method,
            path: url.path().split('/').skip(2).map(decode).collect(),
            query: url.query_pairs().into_owned().collect(),
            body,
        })
    }

    fn param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(key, value)| key == name && !value.is_empty())
            .map(|(_, value)| value.as_str())
    }

    fn number<T: std::str::FromStr>(&self, name: &str) -> Result<Option<T>> {
        let Some(text) = self.param(name) else {
            return Ok(None);
        };
        match text.parse() {
            Ok(number) => Ok(Some(number)),
            Err(_) => fail!(Usage, "'{name}' must be a number."),
        }
    }

    fn json<T: DeserializeOwned>(&self) -> Result<T> {
        match serde_json::from_slice(self.body) {
            Ok(value) => Ok(value),
            Err(e) => fail!(Usage, "Invalid request: {e}"),
        }
    }
}

pub fn handle(context: &Context, request: &ApiRequest, authorized: bool) -> Result<Value> {
    let path: Vec<&str> = request.path.iter().map(String::as_str).collect();
    let route = (request.method, path.as_slice());
    if let ("POST", ["login"]) = route {
        return login(context, request);
    }
    if !authorized {
        fail!(Unauthorized, "Open the dashboard with: schedx dashboard");
    }
    if let ("POST", ["login-code"]) = route {
        return Ok(json!({
            "code": context.auth.new_code(),
            "read_only": context.read_only,
        }));
    }
    if context.read_only && request.method != "GET" {
        fail!(Security, "This dashboard is read-only.");
    }

    match route {
        ("GET", ["meta"]) => meta(context),
        ("GET", ["overview"]) => overview(context, request),

        ("GET", ["jobs"]) => list_jobs(context),
        ("POST", ["jobs"]) => create_job(request),
        ("GET", ["jobs", id]) => show_job(context, id),
        ("PATCH", ["jobs", id]) => saved_job(&jobs::edit(id, request.json()?)?, Vec::new()),
        ("DELETE", ["jobs", id]) => job(&jobs::remove(id)?),
        ("POST", ["jobs", id, "run"]) => Ok(json!({ "run_id": runs::start(&jobs::find(id)?)? })),
        ("POST", ["jobs", id, "stop"]) => value(&runs::stop(id)?),
        ("POST", ["jobs", id, "pause"]) => job(&jobs::pause(id)?),
        ("POST", ["jobs", id, "resume"]) => job(&jobs::resume(id)?),
        ("POST", ["jobs", id, "skip"]) => job(&jobs::skip(id, 1)?),
        ("POST", ["jobs", id, "unskip"]) => job(&jobs::clear_skips(id)?),
        ("GET", ["preview"]) => value(&jobs::preview(
            request.param("schedule").unwrap_or_default(),
            PREVIEW_COUNT,
        )?),

        ("GET", ["runs"]) => list_runs(context, request),
        ("GET", ["runs", job_id, run_id]) => show_run(job_id, run_id),
        ("GET", ["runs", job_id, run_id, "log"]) => read_log(request, job_id, run_id),

        ("GET", ["manifests"]) => value(&manifests::list()?),
        ("POST", ["manifests", name, "up"]) => apply_manifest(name, request),
        ("POST", ["manifests", name, "down"]) => {
            let options: ManifestOptions = request.json()?;
            value(&manifests::down(
                &Target::Name(name),
                options.dry_run,
                false,
            )?)
        }

        ("GET", ["settings"]) => value(&settings::all()?),
        ("PATCH", ["settings"]) => change_settings(request),
        ("GET", ["agents"]) => value(&agents::list()?),
        ("POST", ["agents"]) => add_agent(request),
        ("POST", ["agents", "detect"]) => value(&agents::detect(false)?),
        ("DELETE", ["agents", name]) => {
            agents::remove(name)?;
            value(&agents::list()?)
        }

        ("GET", ["health"]) => value(&health::diagnose(Utc::now())),
        ("POST", ["health", "fix"]) => {
            let fixed = health::fix(Utc::now());
            Ok(json!({ "fixed": fixed, "findings": health::diagnose(Utc::now()) }))
        }
        _ => fail!(NotFound, "There is no such API route."),
    }
}

fn value(view: &impl serde::Serialize) -> Result<Value> {
    Ok(serde_json::to_value(view)?)
}

fn job(job: &Job) -> Result<Value> {
    value(&JobView::new(job, Utc::now()))
}

fn login(context: &Context, request: &ApiRequest) -> Result<Value> {
    #[derive(Deserialize)]
    struct Login {
        code: String,
    }
    let login: Login = request.json()?;
    match context.auth.redeem(&login.code) {
        Some(token) => Ok(json!({ "token": token })),
        None => fail!(
            Unauthorized,
            "This link has been used or has expired. Run again: schedx dashboard"
        ),
    }
}

fn meta(context: &Context) -> Result<Value> {
    Ok(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "home": paths::schedx_home()?,
        "read_only": context.read_only,
        "scheduler": overview::scheduler_state(Utc::now()),
    }))
}

fn overview(context: &Context, request: &ApiRequest) -> Result<Value> {
    let Some(range) = Range::parse(request.param("range").unwrap_or("24h")) else {
        fail!(Usage, "'range' must be 24h, 7d, or 30d.");
    };
    let now = Utc::now();
    let (overview, activity) = context.history.with(|records| {
        (
            overview::from_records(now, records),
            activity::activity(records, range, now),
        )
    })?;
    let mut result = value(&overview?)?;
    result["activity"] = value(&activity)?;
    Ok(result)
}

fn list_jobs(context: &Context) -> Result<Value> {
    let now = Utc::now();
    let state = state::load_state()?;
    let mut recent = context.history.with(activity::recent_runs)?;
    let jobs = state
        .jobs
        .values()
        .map(|job| {
            let mut view = value(&JobView::new(job, now))?;
            view["recent_runs"] = value(&recent.remove(&job.id).unwrap_or_default())?;
            Ok(view)
        })
        .collect::<Result<Vec<Value>>>()?;
    Ok(jobs.into())
}

fn show_job(context: &Context, id: &str) -> Result<Value> {
    let now = Utc::now();
    let job = jobs::find(id)?;
    let mut view = value(&JobView::new(&job, now))?;
    let stats = context
        .history
        .with(|records| activity::job_stats(records, &job.id))?;
    view["stats"] = value(&stats)?;
    view["next_runs"] = value(&overview::next_runs(&job, now, PREVIEW_COUNT))?;
    view["problems"] = value(&health::check_new_job(&job))?;
    Ok(view)
}

fn create_job(request: &ApiRequest) -> Result<Value> {
    let job = jobs::create(request.json::<JobInput>()?)?;
    saved_job(&job, backend::ensure_running().notes)
}

/// A new or changed job with what the user should know about it.
fn saved_job(job: &Job, mut notes: Vec<String>) -> Result<Value> {
    notes.extend(health::check_new_job(job).into_iter().map(|f| f.message));
    let mut view = value(&JobView::new(job, Utc::now()))?;
    view["notes"] = notes.into();
    Ok(view)
}

fn list_runs(context: &Context, request: &ApiRequest) -> Result<Value> {
    let offset = request.number("offset")?.unwrap_or(0);
    let limit = request
        .number("limit")?
        .unwrap_or(DEFAULT_PAGE)
        .min(MAX_PAGE);
    let job_id = request.param("job");
    let status = request.param("status");
    let matches = |record: &&RunRecord| {
        job_id.is_none_or(|id| record.job_id == id)
            && status.is_none_or(|status| match status {
                "problem" => record.status.is_failure(),
                status => record.status.as_str() == status,
            })
    };
    let now = Utc::now();
    context.history.with(|records| {
        let total = records.iter().filter(matches).count();
        let page: Vec<RunView> = records
            .iter()
            .rev()
            .filter(matches)
            .skip(offset)
            .take(limit)
            .map(|record| RunView::new(record, now))
            .collect();
        json!({ "runs": page, "total": total })
    })
}

fn show_run(job_id: &str, run_id: &str) -> Result<Value> {
    // Refuses ids that would lead to other files.
    logger::run_log_path(job_id, run_id)?;
    if let Some(run) = running::get(job_id).filter(|run| run.run_id == run_id) {
        let mut view = value(&run)?;
        view["status"] = "running".into();
        return Ok(view);
    }
    match history::find_record(job_id, run_id)? {
        Some(record) => value(&RunView::new(&record, Utc::now())),
        None => fail!(NotFound, "Run {run_id} not found."),
    }
}

/// A piece of a log. Without an offset it is the last piece; the client
/// passes on `end` to get what was added since.
fn read_log(request: &ApiRequest, job_id: &str, run_id: &str) -> Result<Value> {
    let path = runs::log_path(job_id, run_id)?;
    // Asked first: output may still arrive between the two steps, and must
    // not be mistaken for the last.
    let running = running::get(job_id).is_some_and(|run| run.run_id == run_id);
    let offset = match request.number("offset")? {
        Some(offset) => offset,
        None => size_of(&path)?.saturating_sub(LOG_PIECE_BYTES),
    };
    let (mut bytes, end) = logger::read_from(&path, offset, LOG_PIECE_BYTES)?;
    let start = end - bytes.len() as u64;
    if running || bytes.len() as u64 == LOG_PIECE_BYTES {
        bytes.truncate(complete_utf8(&bytes));
    }
    let end = start + bytes.len() as u64;
    Ok(json!({
        "content": String::from_utf8_lossy(&bytes),
        "start": start,
        "end": end,
        // Not when all that is left is half a character.
        "more": end > start && end < size_of(&path)?,
        "running": running,
    }))
}

fn size_of(path: &Path) -> Result<u64> {
    Ok(std::fs::metadata(path)?.len())
}

/// Length without a character that is cut off at the end.
fn complete_utf8(bytes: &[u8]) -> usize {
    let len = bytes.len();
    for back in 1..=len.min(3) {
        let needed = match bytes[len - back] {
            0x80..=0xBF => continue,
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF7 => 4,
            _ => 1,
        };
        return if needed > back { len - back } else { len };
    }
    len
}

#[derive(Deserialize)]
struct ManifestOptions {
    #[serde(default)]
    dry_run: bool,
}

/// Apply a known manifest again, from its file.
fn apply_manifest(name: &str, request: &ApiRequest) -> Result<Value> {
    let options: ManifestOptions = request.json()?;
    let Some(manifest) = manifests::list()?.into_iter().find(|m| m.name == name) else {
        fail!(NotFound, "Manifest '{name}' not found.");
    };
    value(&manifests::up(
        Path::new(&manifest.path),
        options.dry_run,
        false,
    )?)
}

fn change_settings(request: &ApiRequest) -> Result<Value> {
    let changes: Map<String, Value> = request.json()?;
    for (key, value) in &changes {
        let text = match value {
            Value::Null => None,
            Value::String(text) => Some(text.clone()),
            other => Some(other.to_string()),
        };
        settings::set(key, text.as_deref())?;
    }
    value(&settings::all()?)
}

fn add_agent(request: &ApiRequest) -> Result<Value> {
    #[derive(Deserialize)]
    struct NewAgent {
        name: String,
        #[serde(flatten)]
        profile: AgentProfile,
    }
    let agent: NewAgent = request.json()?;
    agents::add(&agent.name, agent.profile)?;
    value(&agents::list()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_decoded() {
        let url = "/api/jobs/a%20b%2Fc+%26?schedule=every%20day+at+9&empty=";
        let request = ApiRequest::new("GET", url, b"").unwrap();
        assert_eq!(request.path, ["jobs", "a b/c+&"]);
        assert_eq!(request.param("schedule"), Some("every day at 9"));
        assert_eq!(request.param("empty"), None);
    }

    #[test]
    fn half_characters_wait_for_the_rest() {
        let text = "a€😀".as_bytes();
        assert_eq!(complete_utf8(text), 8);
        for cut in 5..8 {
            assert_eq!(complete_utf8(&text[..cut]), 4);
        }
        assert_eq!(complete_utf8(&text[..3]), 1);
        assert_eq!(complete_utf8(&[]), 0);
        assert_eq!(complete_utf8(b"\xffabc"), 4);
    }
}
