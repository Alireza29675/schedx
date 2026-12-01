# SchedX for OpenCode

Open `/schedules` or choose **Schedules** from the OpenCode terminal command palette. The dialog lists SchedX jobs, their next run and latest result. Select a job for its details and recent log output.

## Load the plugin

Use OpenCode V2 (tested with 2.4.3) and SchedX 0.6.1 or later on the same macOS or Linux machine. Add this entry to the existing `plugins` array in `~/.config/opencode/cli.json`:

```json
{
  "plugins": [
    {
      "package": "/absolute/path/to/schedx/integrations/opencode",
      "options": {
        "shortcut": "alt+s"
      }
    }
  ]
}
```

`shortcut` is optional. If a binary is not on the terminal's `PATH`, set `schedxPath` or `opencodePath` in `options` to its absolute path. Start an OpenCode terminal client with this config. This plugin doesn't change your OpenCode config, install either binary, or add a new scheduling service.

## Schedule a task

Choose **New schedule** in the dialog:

- **Standalone task:** starts a fresh `opencode run --standalone` in the current project directory. It has a 15-minute timeout.
- **Send to this session:** pins the open session's ID and queues a message behind work already running. The terminal must be connected to the local shared OpenCode service when you create the schedule. Remote and private-server sessions are not supported. If the target session is deleted, delivery fails instead of creating another session. A successful delivery means OpenCode accepted the message, not that the agent's reply succeeded.

Use a SchedX schedule such as `in 20m`, `every 1h`, or `0 9 * * 1-5`. Cron is interpreted in the SchedX host's time zone. The plugin shows the target and timing before saving. Prompts are stored in the job's local command, so don't include credentials in them.

SchedX runs the jobs through its normal OS backend even when the terminal is closed. OpenCode and provider credentials have to be available to the account that runs that backend. OpenCode's usual permissions still apply. Use the SchedX CLI to edit, pause, or remove schedules.

## Monitoring

The home footer shows a red warning when a job's latest run failed or timed out, or when SchedX or its diagnostics report a problem. Open `/schedules` for the job or diagnostic details. This is based on observed SchedX results; it doesn't prove the host dispatched every expected run or notify you while the host is offline.

## Develop

```sh
npm ci --ignore-scripts
npm run check
npm test
```

To include the integration test against a real SchedX binary, build it from the repo root with `cargo build --locked`, then run:

```sh
SCHEDX_TEST_BINARY=/absolute/path/to/schedx/target/debug/schedx npm test
```

The test uses an isolated SchedX store with the `none` backend and a stub OpenCode executable. It does not send prompts or register OS timers.

Run `npm run smoke` with `tmux` and Python 3.9 or later to exercise both creation modes and the home warning in the real OpenCode TUI. It starts a disposable local OpenCode service and never uses your normal sessions or SchedX store.
