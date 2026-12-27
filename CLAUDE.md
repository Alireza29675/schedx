# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

schedx is a local-first scheduler written in Rust for recurring jobs, AI agent prompts, and webhooks, with a CLI and a web dashboard. All state lives as plain files under `~/.schedx/` (or `SCHEDX_HOME`). The scheduler logic is backend-agnostic: systemd/launchd (or `schedx daemon`) provide the heartbeat tick, but all scheduling decisions happen in Rust.

## Build & Development Commands

```bash
cargo build                          # Debug build
cargo build --release                # Release build (LTO, stripped)
cargo test --locked                  # Run all tests
cargo test --locked -- <test_name>   # Run a single test
cargo fmt --check                    # Check formatting
cargo fmt                            # Auto-format
cargo clippy --all-targets -- -D warnings  # Lint (CI-strict)
```

Tests require `SCHEDX_BACKEND=none` (set automatically by the test harness). The test harness creates a temp `SCHEDX_HOME` per test for isolation.

## Architecture

The codebase is split by responsibility. [docs/ONBOARDING.md](docs/ONBOARDING.md) explains it in depth.

- **`src/cli.rs`**, **`src/main.rs`** — Clap definitions; routing; errors to exit codes
- **`src/commands/`** — Thin handlers: arguments → `ops` → `output::emit(json, &value, || text)`
- **`src/ops/`** — What schedx can do; shared by the CLI, the dashboard API, and manifests
- **`src/dashboard/`** — HTTP server (`http.rs`, `server.rs`), auth, JSON API (`api.rs`), embedded page (`assets/`)
- **`src/engine/`** — Dispatcher, executor, process groups, file locks, run logs, webhooks
- **`src/model/`** — Stored types: `Job` (= `JobSpec` + state), `Action`, `JobSchedule`, `RunRecord`, `AppConfig`
- **`src/schedule/`** — Parse schedules, compute occurrences, describe them in words
- **`src/manifest/`** — `schedx.yaml`: parse, `${VAR}` expansion, pure plan
- **`src/store/`** — Atomic writes, state, history (append-only JSONL), backups, heartbeat, paths
- **`src/backend/`** — Install and check the systemd timer or launchd agent
- **`src/output/`** — `view.rs` (JSON shapes with redaction), text, tables, times
- **`src/util/`** — Ids, redaction, shell syntax detection, finding programs

### Rules

- Behavior belongs in `ops/`; commands and API routes only translate
- Everything that creates or changes a job goes through `ops::job_input::JobInput` (all validation)
- Jobs and runs are shown only through `output::view` (redaction)
- New stored fields need `#[serde(default)]`: files of older versions must load
- A new dashboard asset must be added to the `assets!` list in `dashboard/server.rs` (a test checks this)
- `docs/REFERENCE.md` is the source of `skills/schedx/reference.md` and `llms-full.txt` (a test checks this)

### Core Execution Flow

1. **`_dispatch`** (systemd timer/launchd agent/daemon loop) takes the dispatch lock, records lost runs, finds due jobs, writes `in_flight` claims, spawns detached `_exec` processes
2. **`_exec`** verifies the claim, takes the job lock (overlap prevention), runs the action with retries, writes the log, updates `last_run`/`run_count`, appends to `run-history.jsonl`, and on failure starts `_exec-fallback`

### Three Locking Scopes

- **State lock** (`locks/state.lock`) — guards `jobs.json` and `config.json` mutations
- **Dispatch lock** (`locks/dispatch.lock`) — one dispatcher tick at a time
- **Job lock** (`locks/job-{id}.lock`) — prevents concurrent runs of same job

### Key Design Decisions

- `jobs.json` is source of truth, not systemd/launchd units
- All writes are atomic (temp file → fsync → rename → parent fsync)
- History is append-only (`run-history.jsonl`); `last_run` in jobs.json is just a summary
- `--json` output is a stable public interface used by AI agents
- Overlaps are not started but recorded as `skipped_overlap`
- One-shot jobs transition to `completed` after execution
- Catch-up: run once for the most recent missed time, not per missed tick
- The dashboard can run commands as the user: loopback only by default, token in a header, Host check, strict CSP, no inline scripts, text nodes only

### Exit Codes

0=success, 1=internal error, 2=usage error, 3=not found, 4=schedule parse error, 5=security violation, 6=backend unavailable, 7=job failed, 8=already running

## Testing

Tests are CLI-first integration tests using `assert_cmd` + `predicates`. The harness (`tests/helpers/mod.rs`) creates isolated temp directories with `SCHEDX_BACKEND=none`.

Test files are task-oriented: `cli_*.rs` per command group, `schedule_parse.rs`, `dashboard.rs` (the API over HTTP), `docs.rs` (documentation matches the program), and `reliability.rs` (one test per way in which jobs once ran wrongly; add to it when fixing such a bug).

## Security Invariants

- Default command execution uses `shell-words` argv splitting (no shell). Shell mode requires explicit `--shell` flag.
- Webhooks require `https://` by default; `http://` needs `config allow_insecure_http true`
- Secrets (headers, env, URLs, options such as `--token`) are redacted in output
- Data directory: `0700`, data files: `0600`

## Commit & PR Conventions

Commit messages use **conventional commits** with a `type(scope)` prefix: `fix(ci):`, `ci(release):`, `docs:`, `refactor:`, `feat:`, etc. Scope is optional but preferred when the change targets a specific area (e.g., `scheduler`, `ci`, `actions`). The subject is lowercase and imperative.

PRs target the `main` branch. Releases are triggered automatically when the version in `Cargo.toml` changes on `main`.

## Rust Toolchain

- MSRV: 1.85.0 (pinned in `rust-toolchain.toml`)
- Edition: 2024
- Clippy: pedantic warnings enabled (with specific allows for `module_name_repetitions`, `must_use_candidate`, `missing_errors_doc`, `missing_panics_doc`)
- Format: `max_width = 100`, `use_field_init_shorthand = true`
