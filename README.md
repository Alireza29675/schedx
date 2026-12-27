# schedx

[![CI](https://github.com/Alireza29675/schedx/actions/workflows/ci.yml/badge.svg)](https://github.com/Alireza29675/schedx/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/schedx.svg)](https://crates.io/crates/schedx)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Scheduler CLI for shell commands, AI agent prompts, and webhooks. Local-first, built for humans and agents.

```
schedx add "<when>"  --run | --prompt | --webhook  "<what>"
```

That one line is the whole mental model. When you have more than a few jobs, there's one file: [`schedx.yaml`](#3-put-it-in-a-file).
And to see it all at a glance: [`schedx dashboard`](#2-watch-it-work).

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/Alireza29675/schedx/main/install.sh | sh
```

Or from source:

```bash
cargo install schedx --locked
```

## Quick Start

### 1. Schedule something

```bash
schedx add "every day at 9am" --run "./backup.sh"
```

A schedule plus an action. The schedule reads the way you would say it
(`every 15m`, `weekdays at 18:30`, `tomorrow at 9am`, `in 2h`, or cron:
`0 9 * * 1-5`), and the action is one of three kinds:

```bash
# A command
schedx add "weekdays at 18:00" --shell --run "make report | mail -s Report me"

# An AI agent prompt
schedx add "every friday at 4pm" --prompt "Summarize this week's open pull requests"

# A webhook
schedx add "every 15m" --webhook https://hc-ping.com/your-uuid
```

Not sure what a schedule means? `schedx preview "every mon and thu at 18:00"`.

### 2. Watch it work

```bash
schedx dashboard        # everything in the browser
schedx status           # the same in five lines
schedx logs backup -f   # the output of a run, live
schedx doctor           # is anything wrong, and how to fix it
```

![The schedx dashboard](https://raw.githubusercontent.com/Alireza29675/schedx/main/docs/images/dashboard.png)

The dashboard is part of the same program: no account, no internet connection,
nothing else to install. It listens on your computer only.

### 3. Put it in a file

With more than a few jobs, declare them in a `schedx.yaml`:

```yaml
name: my-jobs
jobs:
  backup:
    schedule: every 6h
    run: restic backup ~/
    shell: true
    retries: 2
  morning-brief:
    schedule: weekdays at 9am
    prompt: Summarize my unread PRs
  slack-ping:
    schedule: every 15m
    webhook: https://hooks.slack.com/services/T/B/X
    headers:
      Authorization: "Bearer ${SLACK_TOKEN}"
```

```bash
schedx up --dry-run   # what would change
schedx up             # make schedx match the file
schedx down           # remove what the file created
```

Edit the file and run `up` again: changed jobs are updated in place, deleted ones
removed, and jobs from `schedx add` never touched. A new machine is one
`schedx up` away from your whole setup. See the
[format](docs/REFERENCE.md#declarative-manifests-schedxyaml) and
[recipes](docs/EXAMPLES.md#the-schedxyaml-way).

## You can rely on it

- **A run that fails says so.** Retries with growing delays, a command to notify
  you, and a history with the full output of every run
- **Nothing gets lost.** After sleep, a crash, or a reboot, schedx catches up
  once. A run that disappeared is recorded, not forgotten
- **Jobs never pile up.** A job that is still running is not started again, and
  a time limit stops it with everything it has started
- **Mistakes surface early.** `add` refuses a schedule it cannot understand, a
  pipe without a shell, and a duplicate name; `doctor` finds the rest
- **Plain files.** No database, no cloud. Everything is in `~/.schedx/`, written
  atomically and backed up
- **Your system does the ticking.** systemd on Linux and launchd on macOS, set up
  by itself, or `schedx daemon` in a container
- **`--json` everywhere**, for scripts and agents

## Use schedx from your AI agent

schedx ships an agent skill — a `SKILL.md` that teaches Claude Code, Codex,
Gemini CLI, Cursor, and opencode how to drive schedx. Install it once and your
agent can schedule, list, and manage jobs on your behalf.

```bash
npx skills add Alireza29675/schedx
```

That installs the skill into every agent it finds. Target one with `-a`
(`claude-code`, `codex`, `cursor`, `gemini-cli`, `opencode`):

```bash
npx skills add Alireza29675/schedx -a claude-code
```

No Node? `schedx setup` installs the same skill straight from the binary — no
network, and version-matched to your installed schedx so it never drifts:

```bash
schedx setup           # detect your agents and install for each
schedx setup --list    # show what's installed and its version
```

Both paths write the same canonical skill (`skills/schedx/`). See the
[skill reference](skills/schedx/reference.md) for everything the agent learns.

## Why I Built This

AI agents are great at doing things right now. But most real work happens over
time — a security audit that runs every night, a news digest compiled every
morning, a deploy pipeline that checks back in 30 minutes. There was no clean
way to give agents the time dimension. cron wasn't built for this. launchd
wasn't built for this. So I built schedx.

I've been using it daily for months — my agent schedules its own security
reviews, compiles my morning news briefing, and checks back on deploys. The
idea underneath is simple: if your agent can run a command, it can schedule
one.

## Examples

The pattern that sold me on it: two agents audit at night, a third judges, and
I only hear about it when something is wrong.

```yaml
name: security
jobs:
  audit:
    schedule: every day at 2am
    shell: true
    timeout: 1h
    run: |
      claude -p 'Scan this machine: open ports, failed logins, unusual processes' > audit-a.md &&
      codex exec 'Review the network connections and firewall rules of this host' > audit-b.md &&
      cat audit-a.md audit-b.md |
        claude -p 'You are a security judge. Alert me only if one of these reports needs attention'
```

[docs/EXAMPLES.md](docs/EXAMPLES.md) has the full recipe collection — DevOps,
webhooks, agent workflows, one-shot tasks, monitoring, and manifests.

## How It Compares

| | cron | launchd | at | schedx |
|---|---|---|---|---|
| **Schedules** | Cron expressions | Calendar intervals (XML plists) | One time, once | `weekdays at 9am`, `every 6h`, `in 30m`, cron, timestamps |
| **Agent prompts** | — | — | — | `--prompt`, first-class |
| **History & logs** | — | Last exit status | — | Every run, with its output |
| **Retries, alerts, time limits** | — | — | — | ✓ |
| **Dashboard** | — | — | — | `schedx dashboard` |
| **Structured output** | — | — | — | `--json` on every command |

## Security

- Owner-only permissions on all data files and directories
- HTTPS required for webhooks by default (`http://` must be explicitly allowed)
- Secrets are hidden in all output
- The dashboard needs a secret token and listens on this computer only
- No shell interpretation unless you pass `--shell` explicitly

Full policy in [SECURITY.md](SECURITY.md).

## Update

```bash
schedx upgrade
```

No silent background updates. Upgrades are always explicit.

## Status

Pre-1.0. Semantic versioning applies, but breaking changes can still happen in minor releases while the CLI and persistence model settle. Linux and macOS only.

## Contributing

- [Contributor guide](docs/ONBOARDING.md)
- [Release process](docs/RELEASING.md)

## License

MIT
