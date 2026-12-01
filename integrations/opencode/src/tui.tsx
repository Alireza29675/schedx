import { Plugin } from "@opencode/plugin/tui"
import { createSignal, Show } from "solid-js"
import { localSession, type Target } from "./open-code.ts"
import { resolveExecutable, runCommand, terminalText } from "./process.ts"
import { attention, Schedx, type Job, type Snapshot } from "./schedx.ts"

const commandID = "schedx.schedules.open"

type Choice =
  | { kind: "new" | "refresh" | "health" }
  | { kind: "job"; job: Job }

function date(value: string | null): string {
  return value && Number.isFinite(Date.parse(value)) ? new Date(value).toLocaleString() : "-"
}

function summary(job: Job): string {
  const due = job.nextRun && Date.parse(job.nextRun) < Date.now()
  return [
    job.mode,
    job.status,
    job.nextRun ? `${due ? "Due" : "Next"} ${date(job.nextRun)}` : "No next run",
    job.lastStatus ? `Last: ${job.mode === "Current session" && job.lastStatus === "success" ? "queued" : job.lastStatus}` : "",
  ].filter(Boolean).join(" · ")
}

function text(value: unknown): string {
  return value instanceof Error ? terminalText(value.message) : "An unexpected error occurred."
}

function healthDetails(state: Snapshot): string {
  return [
    state.listError,
    state.doctorError,
    ...state.findings.map((item) => `${item.severity}: ${item.message}`),
  ].filter(Boolean).join("\n") || "No diagnostics were reported."
}

export default Plugin.define({
  id: "schedx.schedules",
  setup(context) {
    const option = (key: string) => {
      const value: unknown = context.options[key]
      return typeof value === "string" && value.trim() ? value.trim() : undefined
    }
    const schedx = new Schedx(option("schedxPath") ?? "schedx", async (file, args, options) => {
      return runCommand(await resolveExecutable(file), args, options)
    })
    const [state, setState] = createSignal<Snapshot>()
    const { dialog, router, toast } = context.ui
    let active = true
    let opening = false
    let pending: Promise<Snapshot> | undefined

    function refresh(): Promise<Snapshot> {
      return pending ??= schedx.snapshot().then((result) => {
        if (active) setState(result)
        return result
      }).finally(() => { pending = undefined })
    }

    async function add() {
      const route = router.current()
      const sessionID = route.type === "session" ? route.sessionID : undefined
      const directory = context.location?.directory ?? context.data.location.default().directory
      const kind = await dialog.select<Target["kind"]>({
        title: "Schedule an OpenCode task",
        options: [
          { title: "Standalone task", value: "standalone", description: "Start a fresh OpenCode run in this directory" },
          {
            title: "Send to this session",
            value: "session",
            disabled: !sessionID,
            description: sessionID ? "Queue a message in this session when due" : "Open a session to use this option",
          },
        ],
      })
      if (!kind || !active) return

      const executable = await resolveExecutable(option("opencodePath") ?? "opencode")
      let target: Target = { kind: "standalone", directory }
      if (kind === "session") {
        if (!sessionID) throw new Error("Open an OpenCode session first.")
        const connected = await context.client.server.info({ signal: AbortSignal.timeout(5000) })
        target = await localSession(runCommand, executable, sessionID, connected)
      }

      const name = await dialog.prompt({ title: "Schedule name", placeholder: "Morning brief" })
      if (!name?.trim() || !active) return
      const when = await dialog.prompt({
        title: "When should it run?",
        description: "Cron uses the SchedX host's time zone.",
        placeholder: "in 20m, every 1h, or 0 9 * * 1-5",
      })
      if (!when?.trim() || !active) return
      const prompt = await dialog.prompt({
        title: target.kind === "session" ? "Message to queue" : "Prompt for the standalone task",
      })
      if (!prompt?.trim() || !active) return

      const destination = target.kind === "session"
        ? `${terminalText(target.title)} (${target.sessionID})\nQueues behind work in progress.`
        : "A new OpenCode run"
      const confirmed = await dialog.confirm({
        title: "Create schedule?",
        message: [
          `${terminalText(name.trim())}: ${terminalText(when.trim())}`,
          destination,
          context.ui.format.path(target.directory),
          terminalText(prompt).slice(0, 250) + (prompt.length > 250 ? "…" : ""),
        ].join("\n"),
        label: { confirm: "Schedule", cancel: "Cancel" },
      })
      if (!confirmed || !active) return

      try {
        const job = await schedx.add({ name, when, prompt, target, executable })
        if (active) toast.show({ title: "Schedule saved", message: `${terminalText(name.trim())} (${terminalText(job)})`, variant: "success" })
      } catch (error) {
        throw new Error(`${text(error)}\nCheck the list before retrying in case SchedX saved the job.`)
      }
    }

    async function inspect(job: Job) {
      const lines = [
        `${job.mode} · ${job.status}`,
        `Schedule: ${job.schedule}`,
        `Next: ${date(job.nextRun)}`,
        `Last: ${date(job.lastRun)}${job.lastStatus ? ` (${job.lastStatus})` : ""}`,
        `ID: ${terminalText(job.id)}`,
      ]
      if (job.mode === "Current session") {
        lines.push("Success means OpenCode accepted the message, not that the reply finished.")
      }
      if (job.lastRun) {
        try {
          lines.push("", "Latest log:", await schedx.log(job.id))
        } catch (error) {
          lines.push("", `Log unavailable: ${text(error)}`)
        }
      }
      if (active) await dialog.alert({ title: job.name, message: lines.join("\n") })
    }

    async function openSchedules() {
      if (opening || !active) return
      opening = true
      try {
        while (active) {
          const current = await refresh()
          if (!active) return
          const choice = await dialog.select<Choice>({
            title: current.jobs ? `Schedules (${current.jobs.length})` : "Schedules",
            options: [
              { title: "New schedule", value: { kind: "new" }, disabled: !current.jobs, category: "Actions" },
              { title: "Scheduler health", value: { kind: "health" }, description: attention(current) ?? "Run diagnostics", category: "Actions" },
              { title: "Refresh", value: { kind: "refresh" }, category: "Actions" },
              ...(current.jobs ?? []).map((job) => ({
                title: job.name,
                value: { kind: "job" as const, job },
                description: summary(job),
                category: job.failed ? "Needs attention" : "Jobs",
              })),
            ],
          })
          if (!choice || !active) return
          try {
            if (choice.kind === "new") await add()
            if (choice.kind === "job") await inspect(choice.job)
            if (choice.kind === "health") {
              await dialog.alert({ title: "SchedX health", message: healthDetails(current) })
            }
          } catch (error) {
            if (active) await dialog.alert({ title: "SchedX", message: text(error) })
          }
        }
      } finally {
        opening = false
      }
    }

    context.keymap.layer(() => ({
      mode: "global",
      commands: [{
        id: commandID,
        title: "Schedules",
        description: "View SchedX jobs and schedule OpenCode tasks",
        group: "SchedX",
        bind: option("shortcut"),
        palette: true,
        slash: { name: "schedules" },
        run: openSchedules,
      }],
      bindings: [commandID],
    }))
    const removeStatus = context.ui.slot({
      append: "home.footer.status",
      render: () => (
        <Show when={attention(state())}>
          {(message) => (
            <box onMouseDown={() => { void openSchedules() }}>
              <text fg={context.theme.text.feedback.error.base}>{message()} · /schedules</text>
            </box>
          )}
        </Show>
      ),
    })
    void refresh()
    const interval = setInterval(() => {
      if (router.current().type === "home") void refresh()
    }, 60_000)
    return () => {
      active = false
      clearInterval(interval)
      removeStatus()
    }
  },
})
