import { isAbsolute } from "node:path"
import { commandError, object, readJson, type RunCommand } from "./process.ts"

export const STANDALONE_TAG = "opencode-standalone"
export const SESSION_TAG = "opencode-session"

export type Target =
  | { kind: "standalone"; directory: string }
  | { kind: "session"; directory: string; sessionID: string; title: string }

interface ServerIdentity {
  pid: number
  hostname?: string
  urls: readonly string[]
}

function sessionPath(sessionID: string): string {
  return `/api/session/${encodeURIComponent(sessionID)}`
}

/** Match the local service the timer will use. Never fall back to another session. */
export async function localSession(
  run: RunCommand,
  executable: string,
  sessionID: string,
  connected: ServerIdentity,
): Promise<Extract<Target, { kind: "session" }>> {
  const local = await run(executable, ["api", "GET", "/api/info"])
  if (local.exitCode !== 0) throw commandError("OpenCode service lookup", local)
  const server = object(readJson(local.stdout, "OpenCode service lookup"))
  if (
    server?.pid !== connected.pid ||
    server.hostname !== connected.hostname ||
    !Array.isArray(server.urls) ||
    !server.urls.some((url) => typeof url === "string" && connected.urls.includes(url))
  ) {
    throw new Error("Open this session on your local shared OpenCode service. Remote and private servers aren't supported.")
  }

  const result = await run(executable, ["api", "GET", sessionPath(sessionID)])
  if (result.exitCode !== 0) {
    if (result.stderr.includes("HTTP 404")) {
      throw new Error("This session no longer exists on the local OpenCode service.")
    }
    throw commandError("OpenCode session lookup", result)
  }
  const info = object(object(readJson(result.stdout, "OpenCode session lookup"))?.data)
  const directory = object(info?.location)?.directory
  if (info?.id !== sessionID || typeof directory !== "string" || !isAbsolute(directory)) {
    throw new Error("Could not verify the session and its working directory on the local service.")
  }
  const title = typeof info.title === "string" ? info.title : sessionID
  return { kind: "session", directory, sessionID, title }
}

export function openCodeArgv(executable: string, target: Target, prompt: string): string[] {
  if (!isAbsolute(executable)) throw new Error("OpenCode needs an absolute executable path.")
  if (!isAbsolute(target.directory)) throw new Error("OpenCode needs an absolute working directory.")
  if (!prompt.trim() || prompt.includes("\0")) throw new Error("Enter a non-empty OpenCode prompt.")
  if (target.kind === "standalone") return [executable, "run", "--standalone", "--", prompt]
  return [
    executable,
    "api",
    "POST",
    `${sessionPath(target.sessionID)}/prompt`,
    "--data",
    JSON.stringify({ text: prompt, delivery: "queue", resume: true, metadata: { source: "schedx" } }),
  ]
}

/** SchedX decodes --run with shell-words, without a shell unless explicitly requested. */
export function quoteArgv(argv: string[]): string {
  return argv.map((arg) => `'${arg.replaceAll("'", "'\\''")}'`).join(" ")
}
