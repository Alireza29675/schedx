# schedx AGENTS.md Snippet

Copy the section below into your project's `AGENTS.md` file to teach AI coding agents how to use schedx in your project.

---

## schedx

This project uses [schedx](https://github.com/Alireza29675/schedx) for scheduling recurring jobs, AI agent prompts, and webhooks.

**Quick reference:**
- `schedx add "<schedule>" --run|--prompt|--webhook` — create a scheduled job
- `schedx list [--json]` — list active jobs
- `schedx run <job>` — run a job now
- `schedx logs <job>` — show its output
- `schedx history [--json]` — list past runs
- `schedx doctor` — find out why jobs do not run

**Schedule formats:** `every 5m`, `weekdays at 9am`, `0 9 * * 1-5` (cron), `in 30m`, `tomorrow at 9am`, timestamps.

**Action types:** `--run` (command; add `--shell` for pipes and the like), `--prompt` (AI agent), `--webhook` (HTTP request).

For full CLI reference: https://github.com/Alireza29675/schedx/blob/main/docs/REFERENCE.md
