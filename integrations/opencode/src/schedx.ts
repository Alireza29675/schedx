import { openCodeArgv, quoteArgv, SESSION_TAG, STANDALONE_TAG, type Target } from "./open-code.ts"
import { commandError, object, readJson, terminalText, type RunCommand } from "./process.ts"

export interface Job {
  id: string
  name: string
  status: string
  schedule: string
  mode: string
  nextRun: string | null
  lastRun: string | null
  lastStatus: string | null
  failed: boolean
}

interface Finding {
  severity: "ok" | "warn" | "error"
  message: string
}

export interface Snapshot {
  jobs?: Job[]
  listError?: string
  findings: Finding[]
  doctorError?: string
}

interface AddInput {
  name: string
  when: string
  prompt: string
  target: Target
  executable: string
}

const failedStatuses = new Set(["failed", "timeout", "internal_error"])
const nullableText = (value: unknown) => typeof value === "string" ? terminalText(value) : null
const errorText = (cause: unknown) => cause instanceof Error ? terminalText(cause.message) : "Unknown error"

function jobs(value: unknown): Job[] {
  if (!Array.isArray(value)) throw new Error("Unrecognized SchedX jobs response.")
  return value.map((value) => {
    const item = object(value)
    if (typeof item?.id !== "string" || typeof item.status !== "string" || typeof item.schedule_input !== "string") {
      throw new Error("Unrecognized SchedX job entry.")
    }

    const tags = Array.isArray(item.tags) ? item.tags : []
    const mode = tags.includes(SESSION_TAG) ? "Current session"
      : tags.includes(STANDALONE_TAG) ? "Standalone"
        : nullableText(item.type) ?? "Job"
    const lastStatus = nullableText(item.last_run_status)
    return {
      id: item.id,
      name: nullableText(item.name)?.trim().slice(0, 100) || terminalText(item.id),
      status: terminalText(item.status),
      schedule: terminalText(item.schedule_input),
      mode,
      nextRun: nullableText(item.next_run),
      lastRun: nullableText(item.last_run_at),
      lastStatus,
      failed: item.status !== "archived" && lastStatus !== null && failedStatuses.has(lastStatus),
    }
  }).sort((a, b) => Number(b.failed) - Number(a.failed))
}

function findings(value: unknown): Finding[] {
  const rows = object(value)?.findings
  if (!Array.isArray(rows)) throw new Error("Unrecognized SchedX diagnostics response.")
  return rows.map((value) => {
    const row = object(value)
    const level = row?.severity
    if ((level !== "ok" && level !== "warn" && level !== "error") || typeof row?.message !== "string") {
      throw new Error("Unrecognized SchedX diagnostic.")
    }
    const hint = nullableText(row.hint)
    return { severity: level, message: terminalText(row.message) + (hint ? ` (${hint})` : "") }
  })
}

export function attention(state: Snapshot | undefined): string | undefined {
  if (!state) return undefined
  if (state.listError) return "SchedX: unavailable"
  const failed = state.jobs?.filter((job) => job.failed).length ?? 0
  const health = state.doctorError ? "check unavailable"
    : state.findings.some((item) => item.severity === "error") ? "check failed"
      : state.findings.some((item) => item.severity === "warn") ? "check warnings"
        : ""
  const parts = [failed ? `${failed} failed` : "", health].filter(Boolean)
  if (parts.length) return `SchedX: ${parts.join(", ")}`
}

export class Schedx {
  readonly #file: string
  readonly #run: RunCommand

  constructor(file: string, run: RunCommand) {
    this.#file = file
    this.#run = run
  }

  async snapshot(): Promise<Snapshot> {
    const [list, doctor] = await Promise.allSettled([this.#list(), this.#doctor()])
    return {
      jobs: list.status === "fulfilled" ? list.value : undefined,
      findings: doctor.status === "fulfilled" ? doctor.value : [],
      listError: list.status === "rejected" ? errorText(list.reason) : undefined,
      doctorError: doctor.status === "rejected" ? errorText(doctor.reason) : undefined,
    }
  }

  async #list(): Promise<Job[]> {
    const result = await this.#run(this.#file, ["list", "--all", "--json"])
    if (result.exitCode !== 0) throw commandError("schedx list", result)
    return jobs(readJson(result.stdout, "schedx list"))
  }

  async #doctor(): Promise<Finding[]> {
    const result = await this.#run(this.#file, ["doctor", "--json"])
    if (![0, 1, 2].includes(result.exitCode) || !result.stdout.trim()) {
      throw commandError("schedx doctor", result)
    }
    // Exit codes 1 and 2 can be successful reads of warning/error findings.
    return findings(readJson(result.stdout, "schedx doctor"))
  }

  async add(input: AddInput): Promise<string> {
    const when = input.when.trim()
    const name = input.name.trim()
    if (!when || when.includes("\0")) throw new Error("Enter a schedule, such as in 20m.")
    if (!name || name.includes("\0") || name.length > 100) throw new Error("Enter a name of at most 100 characters.")
    const argv = openCodeArgv(input.executable, input.target, input.prompt)
    const isSession = input.target.kind === "session"
    const result = await this.#run(this.#file, [
      "add",
      "--json",
      `--name=${name}`,
      `--tag=${isSession ? SESSION_TAG : STANDALONE_TAG}`,
      `--workdir=${input.target.directory}`,
      `--timeout=${isSession ? 60 : 900}`,
      `--run=${quoteArgv(argv)}`,
      "--",
      when,
    ], { timeout: 15_000 })
    if (result.exitCode !== 0) throw commandError("schedx add", result)
    const id = object(readJson(result.stdout, "schedx add"))?.id
    if (typeof id !== "string" || !id) throw new Error("SchedX did not return the saved job ID.")
    return id
  }

  async log(id: string): Promise<string> {
    const result = await this.#run(this.#file, ["logs", "--lines", "12", "--", id])
    if (result.exitCode !== 0) throw commandError("schedx logs", result)
    return terminalText(result.stdout).trim().slice(-1200) || "No output was recorded."
  }
}
