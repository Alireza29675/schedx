# Contributor Guide

For the first hour with the repository: how it is built, how a run happens, and
where to change what. There is also a [visual tour](presentation/index.html).

## The idea

schedx stores job definitions in a plain file and starts jobs when they are due.
A system scheduler (systemd or launchd) only says "a minute has passed"; every
decision is made in Rust, from that file.

```mermaid
flowchart LR
    CLI["commands/"] --> OPS["ops/"]
    WEB["dashboard/"] --> OPS
    YAML["manifest/"] --> OPS
    OPS --> STORE["store/"]
    TICK["systemd, launchd, daemon"] --> DISPATCH["engine/dispatcher"]
    DISPATCH --> EXEC["engine/executor"]
    DISPATCH --> STORE
    EXEC --> STORE
```

## The map

```text
src/
  main.rs      which command calls what; errors to exit codes
  cli.rs       command line definitions (clap)
  commands/    thin: turn arguments into input, call ops, print the result
  ops/         what schedx can do. Used by the CLI, the dashboard, and manifests
  dashboard/   HTTP server, login, JSON API, and the page in assets/
  engine/      dispatcher, executor, processes, locks, logs, webhooks
  schedule/    parse schedules, compute times, describe them in words
  manifest/    schedx.yaml: parse, expand ${VAR}, plan the changes
  model/       the types that are stored
  store/       files: atomic writes, state, history, backups, heartbeat
  backend/     install and check the systemd timer or launchd agent
  output/      views (JSON), text, tables, times
  util/        ids, redaction, shell syntax detection, finding programs
tests/         the program as a user sees it; one file per topic
```

Three rules keep this simple:

1. **Behavior lives in `ops/`.** Commands and API routes only translate. If you
   write an `if` about jobs in `commands/` or `dashboard/api.rs`, it probably
   belongs in `ops/`.
2. **One way in.** Whatever creates or changes a job goes through
   [`JobInput`](../src/ops/job_input.rs), which holds all validation.
3. **One way out.** Jobs and runs leave through [`output/view.rs`](../src/output/view.rs),
   which hides secrets. Never serialize a `Job` for a user.

## How a job is added

`schedx add "every 1h" --run "echo hello"`:

1. `cli.rs` parses the arguments, `commands/jobs.rs` makes them a `JobInput`
2. `ops/jobs.rs` validates it into a `JobSpec`, parses the schedule, checks the
   name, and writes `jobs.json` under the state lock
3. `backend::ensure_running()` installs the system service if nothing ticks yet
4. `ops/health.rs` checks the new job for problems, such as a missing program
5. `commands/jobs.rs` prints it

The dashboard sends the same `JobInput` as JSON and shares steps 2 to 4.

## How a job runs

```mermaid
flowchart TD
    TICK["_dispatch"] --> LOST["Record runs whose process disappeared"]
    LOST --> DUE{"Due?"}
    DUE -- "yes, but still running" --> OVERLAP["Record skipped_overlap"]
    DUE -- "yes, but to be skipped" --> COUNT["Count down"]
    DUE -- yes --> CLAIM["Write a claim to jobs.json"]
    CLAIM --> SPAWN["Start a detached _exec"]
    SPAWN --> LOCK["_exec: check the claim, take the job lock"]
    LOCK --> RUN["Run the action, retry if it fails"]
    RUN --> RECORD["History, last_run, counters"]
    RECORD --> FAIL{"Failed?"}
    FAIL -- yes --> HOOK["Start the on_failure command"]
```

- A **claim** (`in_flight`) is written before the process starts, so that no tick
  starts a job twice. A claim without a process that holds the job lock is
  recorded as lost after 30 seconds. If only its runner died, the command itself
  is ended first ([`leftovers.rs`](../src/engine/leftovers.rs)).
- `_exec` is **detached**: it survives the end of the daemon and a restart of the
  service. Its children are in a process group of their own, so that a time
  limit or `stop` ends all of them.
- The three **locks**: `state.lock` for changes of `jobs.json` and
  `config.json`, `dispatch.lock` for one tick at a time, and `job-<id>.lock`
  for one run of a job at a time. The system releases a lock when its process
  dies, so there are no stale ones.

## Storage

Everything is in `~/.schedx`, or `SCHEDX_HOME`; see
[`store/paths.rs`](../src/store/paths.rs). `jobs.json` is the source of truth;
its `last_run` is only a summary of `run-history.jsonl`. Files are replaced
atomically: temporary file, fsync, rename, fsync of the directory.

New fields need `#[serde(default)]`, because the files of older versions must
load. Users have jobs that they do not want to add again.

## The dashboard

`assets/` is plain HTML, CSS, and ES modules, compiled into the binary. There is
no build step and there are no packages. A page is a function that returns an
element with a `refresh` method; `js/dom.js` has the few helpers. Text from
outside only ever becomes text nodes, and the content security policy forbids
inline scripts and styles.

`dashboard/http.rs` is a small HTTP/1.1 server: one request per connection, one
thread per connection, with limits on size, time, and number.

To work on it:

```bash
export SCHEDX_HOME=/tmp/schedx-dev SCHEDX_BACKEND=none
cargo run -- daemon --dashboard
```

## Where to change what

| Change | Start in |
|--------|----------|
| A command | `cli.rs`, `main.rs`, then `ops/` and a thin handler in `commands/` |
| A property of jobs | `model/spec.rs`, `ops/job_input.rs`, then `cli.rs`, `manifest/parse.rs`, `output/view.rs`, and `js/job-form.js` |
| A setting | the table in `ops/settings.rs`; the CLI and the dashboard follow |
| A schedule format | `schedule/parser.rs`, and `describe.rs` to say it in words |
| A health check | `ops/health.rs` |
| An API route | the table in `dashboard/api.rs` |
| Manifest behavior | `manifest/plan.rs`: a pure function with a test per case |

## Tests

```bash
cargo test --locked
cargo fmt --check
cargo clippy --all-targets -- -D warnings
```

Most tests run the real program in a temporary `SCHEDX_HOME` with
`SCHEDX_BACKEND=none`; [`tests/helpers`](../tests/helpers/mod.rs) makes that
short. Unit tests cover pure logic such as schedules, plans, and redaction.
`tests/reliability.rs` holds one test per way in which jobs once ran wrongly:
when you fix such a bug, add it there.

`docs/REFERENCE.md` has two copies, for the skill and for language models. A test
tells you when to copy it again.
