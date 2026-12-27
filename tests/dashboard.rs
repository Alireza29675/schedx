//! The dashboard over HTTP, as a browser (or an attacker) would use it.

mod helpers;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

use helpers::{Running, TestEnv, wait_for};
use serde_json::{Value, json};

struct Dashboard {
    env: TestEnv,
    _process: Running,
    base: String,
    token: String,
}

impl Dashboard {
    fn start(extra: &[&str]) -> Self {
        let env = TestEnv::new();
        let args = [&["dashboard", "--port", "0", "--no-open"], extra].concat();
        let mut process = env.spawn(&args);
        let mut line = String::new();
        BufReader::new(process.0.stdout.take().expect("stdout is piped"))
            .read_line(&mut line)
            .expect("the dashboard prints its address");
        let url = line.trim().trim_start_matches("Dashboard: ");
        let (base, token) = url.split_once("/#token=").expect("address with token");
        Self {
            base: base.to_string(),
            token: token.to_string(),
            env,
            _process: process,
        }
    }

    fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String) {
        let mut request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .allow_non_standard_methods(true)
            .proxy(None)
            .build()
            .into();
        let mut response = agent
            .run(request.body(body.to_string()).expect("valid request"))
            .expect("an answer");
        let text = response.body_mut().read_to_string().expect("text");
        (response.status().as_u16(), text)
    }

    fn api(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let token = format!("Bearer {}", self.token);
        let path = format!("/api/{path}");
        let body = body.to_string();
        let (status, text) = self.send(method, &path, &[("Authorization", &token)], &body);
        (status, serde_json::from_str(&text).expect("JSON"))
    }

    fn ok(&self, method: &str, path: &str, body: &Value) -> Value {
        let (status, answer) = self.api(method, path, body);
        assert_eq!(status, 200, "{method} {path}: {answer}");
        answer
    }

    fn get(&self, path: &str) -> Value {
        self.ok("GET", path, &Value::Null)
    }
}

#[test]
fn only_the_token_opens_the_api() {
    let dashboard = Dashboard::start(&[]);
    let (page, _) = dashboard.send("GET", "/", &[], "");
    assert_eq!(page, 200);
    for headers in [vec![], vec![("Authorization", "Bearer wrong")]] {
        let (status, _) = dashboard.send("GET", "/api/jobs", &headers, "");
        assert_eq!(status, 401);
    }
    assert_eq!(dashboard.get("jobs"), json!([]));
}

#[test]
fn other_host_names_are_refused() {
    let dashboard = Dashboard::start(&[]);
    let token = format!("Bearer {}", dashboard.token);
    let headers = [("Host", "evil.example"), ("Authorization", token.as_str())];
    let (status, _) = dashboard.send("GET", "/api/jobs", &headers, "");
    assert_eq!(status, 403);
}

#[test]
fn login_codes_work_once() {
    let dashboard = Dashboard::start(&[]);
    let code = dashboard.ok("POST", "login-code", &Value::Null);
    let login = |code: &Value| dashboard.send("POST", "/api/login", &[], &code.to_string());
    let (status, answer) = login(&code);
    assert_eq!(status, 200);
    assert!(answer.contains(&dashboard.token));
    assert_eq!(login(&code).0, 401);
}

#[test]
fn a_job_through_its_whole_life() {
    let dashboard = Dashboard::start(&[]);
    let job = dashboard.ok(
        "POST",
        "jobs",
        &json!({
            "name": "from the browser",
            "schedule": "every day at 9am",
            "command": "echo \"$API_TOKEN\" | wc -c",
            "shell": true,
            "env": { "API_TOKEN": "s3cret" },
        }),
    );
    assert_eq!(job["schedule"], "Every day at 09:00");
    assert!(!job.to_string().contains("s3cret"));
    let path = format!("jobs/{}", job["id"].as_str().expect("id"));

    // The form sends the placeholder back; the secret must survive that.
    let edit = json!({ "env": job["env"], "tags": ["web"] });
    dashboard.ok("PATCH", &path, &edit);
    let run = dashboard.ok("POST", &format!("{path}/run"), &Value::Null);
    let run_path = format!(
        "runs/{}/{}",
        job["id"].as_str().expect("id"),
        run["run_id"].as_str().expect("run id")
    );
    wait_for(|| {
        let (status, run) = dashboard.api("GET", &run_path, &Value::Null);
        status == 200 && run["status"] == "success"
    });
    let log = dashboard.get(&format!("{run_path}/log"));
    assert_eq!(log["content"].as_str().map(str::trim), Some("7"));
    let rest = dashboard.get(&format!("{run_path}/log?offset={}", log["end"]));
    assert_eq!(rest["content"], "");

    let paused = dashboard.ok("POST", &format!("{path}/pause"), &Value::Null);
    assert_eq!(paused["status"], "paused");
    assert_eq!(dashboard.get("overview?range=7d")["jobs"]["paused"], 1);
    assert_eq!(dashboard.get("runs?status=problem")["total"], 0);
    assert_eq!(dashboard.get("runs")["total"], 1);

    dashboard.ok("DELETE", &path, &Value::Null);
    assert_eq!(dashboard.api("GET", &path, &Value::Null).0, 404);
}

#[test]
fn mistakes_are_explained() {
    let dashboard = Dashboard::start(&[]);
    for (method, path, body, status, code) in [
        (
            "POST",
            "jobs",
            json!({ "schedule": "every 1h" }),
            400,
            "usage",
        ),
        ("POST", "jobs", json!({ "unknown": 1 }), 400, "usage"),
        (
            "GET",
            "preview?schedule=whenever",
            Value::Null,
            400,
            "invalid_schedule",
        ),
        (
            "GET",
            "runs/..%2F..%2Fetc/passwd/log",
            Value::Null,
            400,
            "usage",
        ),
        ("GET", "nothing", Value::Null, 404, "not_found"),
    ] {
        let (actual, answer) = dashboard.api(method, path, &body);
        assert_eq!(answer["error"]["code"], code, "{path}: {answer}");
        assert_eq!(actual, status, "{path}");
    }
}

#[test]
fn read_only_means_no_changes() {
    let dashboard = Dashboard::start(&["--read-only"]);
    dashboard.env.add("job", "every 1h", "true");
    assert_eq!(dashboard.get("jobs")[0]["name"], "job");
    assert_eq!(dashboard.api("POST", "jobs/job/run", &Value::Null).0, 403);
    assert_eq!(dashboard.api("DELETE", "jobs/job", &Value::Null).0, 403);
}

#[test]
fn settings_agents_and_health_are_available() {
    let dashboard = Dashboard::start(&[]);
    dashboard.ok("PATCH", "settings", &json!({ "log_retention_days": 7 }));
    let settings = dashboard.get("settings").to_string();
    assert!(settings.contains("log_retention_days"));
    assert!(
        dashboard
            .env
            .run(&["config", "log_retention_days"])
            .contains('7')
    );

    let agent = json!({ "name": "echo", "bin": "echo", "args": [], "prompt_stdin": false });
    dashboard.ok("POST", "agents", &agent);
    assert_eq!(dashboard.get("agents")[0]["is_default"], true);
    dashboard.ok("DELETE", "agents/echo", &Value::Null);

    assert!(dashboard.get("health").is_array());
    assert_eq!(dashboard.get("manifests"), json!([]));
}

#[test]
fn hidden_secrets_survive_an_edit() {
    let dashboard = Dashboard::start(&[]);
    let input = json!({
        "schedule": "every 1h",
        "command": "true",
        "env": { "DATABASE_URL": "postgres://bob:s3cret@db/x", "API_TOKEN": "s3cret" },
    });
    let job = dashboard.ok("POST", "jobs", &input);
    assert!(!job.to_string().contains("s3cret"), "{job}");

    let path = format!("jobs/{}", job["id"].as_str().unwrap());
    let mut env = job["env"].clone();
    env["LEVEL"] = "debug".into();
    dashboard.ok("PATCH", &path, &json!({ "env": env }));
    let saved = &dashboard.env.saved_state()["jobs"][job["id"].as_str().unwrap()]["env"];
    assert_eq!(saved["DATABASE_URL"], "postgres://bob:s3cret@db/x");
    assert_eq!(saved["API_TOKEN"], "s3cret");
    assert_eq!(saved["LEVEL"], "debug");
}

#[test]
fn a_placeholder_is_never_saved() {
    let dashboard = Dashboard::start(&[]);
    let input = json!({ "schedule": "every 1h", "url": "https://bob:s3cret@example.com/a" });
    let job = dashboard.ok("POST", "jobs", &input);
    let path = format!("jobs/{}", job["id"].as_str().unwrap());
    let shown = format!("{}?v=2", job["action"]["url"].as_str().unwrap());
    let (status, _) = dashboard.api("PATCH", &path, &json!({ "url": shown }));
    assert_eq!(status, 400);
}

#[test]
fn a_running_dashboard_is_found_but_a_stranger_never_sees_the_token() {
    let dashboard = Dashboard::start(&[]);
    let port = dashboard.base.rsplit(':').next().unwrap();
    let url = dashboard
        .env
        .run(&["dashboard", "--port", port, "--no-open"]);
    assert!(url.contains(&dashboard.token));
    let read_only = ["dashboard", "--port", port, "--no-open", "--read-only"];
    dashboard.env.cmd().args(read_only).assert().code(2);

    let stranger = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = stranger.local_addr().unwrap().port().to_string();
    let args = ["dashboard", "--port", &port, "--no-open"];
    dashboard.env.cmd().args(args).assert().failure();
    stranger.set_nonblocking(true).unwrap();
    assert!(stranger.accept().is_err(), "it was contacted");
}

#[test]
fn invalid_requests_get_a_json_answer() {
    let dashboard = Dashboard::start(&[]);
    let address = dashboard.base.trim_start_matches("http://");
    let mut stream = TcpStream::connect(address).unwrap();
    let head = "POST /api/jobs HTTP/1.1\r\nContent-Length: 99999999\r\n\r\n";
    stream.write_all(head.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(answer.contains(r#""code":"usage""#), "{answer}");
}
