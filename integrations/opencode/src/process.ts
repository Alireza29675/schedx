import { execFile } from "node:child_process"
import { constants } from "node:fs"
import { access, stat } from "node:fs/promises"
import { basename, delimiter, isAbsolute, join } from "node:path"
import { stripVTControlCharacters } from "node:util"

export interface CommandResult {
  stdout: string
  stderr: string
  exitCode: number
}

export type RunCommand = (
  file: string,
  args: string[],
  options?: { cwd?: string; timeout?: number },
) => Promise<CommandResult>

export const runCommand: RunCommand = (file, args, options) =>
  new Promise((resolve, reject) => {
    execFile(
      file,
      args,
      { encoding: "utf8", maxBuffer: 1024 * 1024, timeout: 5000, ...options },
      (error, stdout, stderr) => {
        if (!error || typeof error.code === "number") {
          resolve({ stdout, stderr, exitCode: error ? Number(error.code) : 0 })
          return
        }
        const name = basename(file)
        const reason =
          error.code === "ENOENT"
            ? "not found (check the executable path and working directory)"
            : error.killed
              ? "did not finish before the time limit"
              : error.code === "ERR_CHILD_PROCESS_STDIO_MAXBUFFER"
                ? "returned too much output"
                : "could not run"
        reject(new Error(`${name}: ${reason}.`))
      },
    )
  })

export async function resolveExecutable(file: string): Promise<string> {
  const candidates = isAbsolute(file)
    ? [file]
    : (process.env.PATH ?? "").split(delimiter).filter(isAbsolute).map((dir) => join(dir, file))
  for (const candidate of candidates) {
    try {
      if (!(await stat(candidate)).isFile()) continue
      await access(candidate, constants.X_OK)
      return candidate
    } catch {
      // Try the next entry on PATH.
    }
  }
  throw new Error(`${basename(file)} was not found. Configure its absolute path in cli.json.`)
}

export function terminalText(text: string): string {
  return stripVTControlCharacters(text).replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/g, "")
}

export function commandError(command: string, result: CommandResult): Error {
  const detail = terminalText(result.stderr).trim().slice(0, 400)
  return new Error(`${command} exited with ${result.exitCode}.${detail ? `\n${detail}` : ""}`)
}

export function object(value: unknown): Record<string, unknown> | undefined {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return undefined
  return value as Record<string, unknown>
}

export function readJson(stdout: string, command: string): unknown {
  try {
    return JSON.parse(stdout)
  } catch {
    throw new Error(`${command} did not return valid JSON.`)
  }
}
