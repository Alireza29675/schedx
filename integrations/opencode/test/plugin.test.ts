import assert from "node:assert/strict"
import { mkdtemp, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { test } from "node:test"
import { localSession, openCodeArgv, quoteArgv, type Target } from "../src/open-code.ts"
import { runCommand, type RunCommand } from "../src/process.ts"
import { attention, Schedx } from "../src/schedx.ts"

const response = (value: unknown, exitCode = 0) => ({ stdout: JSON.stringify(value), stderr: "", exitCode })
const directory = "/repo with spaces"
const executable = "/example/bin/opencode"
const sessionID = "ses_example"
const session: Target = { kind: "session", directory, sessionID, title: "Current" }
const server = { pid: 123, hostname: "machine", urls: ["http://127.0.0.1:4096"] }

test("standalone argv separates the prompt from OpenCode options", () => {
  const argv = openCodeArgv(executable, { kind: "standalone", directory }, "--auto")
  assert.deepEqual(argv, [executable, "run", "--standalone", "--", "--auto"])
  assert.equal(quoteArgv(["/repo with spaces", "it's fine", "", "$(printf ignored)"]),
    "'/repo with spaces' 'it'\\''s fine' '' '$(printf ignored)'")
})

test("session argv queues a message for exactly the requested session", () => {
  const prompt = "It's ready\nSummarize it"
  const argv = openCodeArgv(executable, session, prompt)
  assert.deepEqual(argv.slice(0, -1), [
    executable, "api", "POST", `/api/session/${sessionID}/prompt`, "--data",
  ])
  assert.deepEqual(JSON.parse(argv.at(-1)!), {
    text: prompt, delivery: "queue", resume: true, metadata: { source: "schedx" },
  })
})

test("verifies the target is on the service that the timer will use", async () => {
  const calls: string[][] = []
  const run: RunCommand = async (_file, args) => {
    calls.push(args)
    if (args.at(-1) === "/api/info") return response(server)
    return response({ data: { id: sessionID, title: "Current", location: { directory } } })
  }
  assert.deepEqual(await localSession(run, executable, sessionID, server), session)
  assert.deepEqual(calls, [["api", "GET", "/api/info"], ["api", "GET", `/api/session/${sessionID}`]])
})

test("does not look up a remote or private session on the local service", async () => {
  const run: RunCommand = async (_file, args) => {
    assert.deepEqual(args, ["api", "GET", "/api/info"])
    return response(server)
  }
  await assert.rejects(
    localSession(run, executable, sessionID, { ...server, pid: 456 }),
    /local shared OpenCode service/,
  )
})

test("rejects a missing session before any scheduled job can be created", async () => {
  const run: RunCommand = async (_file, args) => args.at(-1) === "/api/info"
    ? response(server)
    : { stdout: "", stderr: "HTTP 404 Not Found", exitCode: 1 }
  await assert.rejects(localSession(run, executable, sessionID, server), /no longer exists/)
})

test("read failures and doctor findings are visible even when the CLI exits nonzero", async () => {
  const run: RunCommand = async (_file, args) => {
    if (args[0] === "list") {
      return response([
        { id: "job_ok", schedule_input: "every 1h", status: "active", tags: [], last_run_status: "success" },
        { id: "job_bad", name: "Brief", schedule_input: "every 1h", status: "active", tags: ["opencode-session"], last_run_status: "timeout" },
        { id: "job_old", schedule_input: "every 1h", status: "archived", tags: [], last_run_status: "failed" },
      ])
    }
    return response({ findings: [{ severity: "error", message: "Timer not loaded" }] }, 2)
  }
  const state = await new Schedx("schedx", run).snapshot()
  assert.equal(state.jobs?.[0]?.mode, "Current session")
  assert.equal(state.jobs?.[2]?.failed, false)
  assert.equal(state.findings[0]?.message, "Timer not loaded")
  assert.equal(attention(state), "SchedX: 1 failed, check failed")

  const missing = await new Schedx("schedx", async () => { throw new Error("Executable not found") }).snapshot()
  assert.equal(missing.jobs, undefined)
  assert.equal(attention(missing), "SchedX: unavailable")
  const empty = await new Schedx("schedx", async (_file, args) =>
    response(args[0] === "list" ? [] : { findings: [] })).snapshot()
  assert.deepEqual(empty.jobs, [])
  assert.equal(attention(empty), undefined)
})

const realSchedx = process.env.SCHEDX_TEST_BINARY
test("both jobs round-trip through real SchedX without shell interpretation or a real timer", { skip: !realSchedx }, async (t) => {
  assert.ok(realSchedx)
  const root = await mkdtemp(join(process.env.SCHEDX_TEST_TMP ?? tmpdir(), "schedx-tui-"))
  t.after(() => rm(root, { force: true, recursive: true }))
  const stub = join(root, "opencode stub")
  await writeFile(stub, `#!/usr/bin/env node\nconsole.log(JSON.stringify({ args: process.argv.slice(2), cwd: process.cwd() }))\n`, { mode: 0o700 })
  const run: RunCommand = (file, args, options) => runCommand("/usr/bin/env", [
    `SCHEDX_HOME=${join(root, "state")}`, "SCHEDX_BACKEND=none", file, ...args,
  ], options)
  const scheduler = new Schedx(realSchedx, run)
  const prompt = "--literal it's \"quoted\"\n$(printf not-executed) ☕"
  for (const target of [{ kind: "standalone" as const, directory: root }, { ...session, directory: root }]) {
    const id = await scheduler.add({ name: `Example ${target.kind}`, when: "in 2h", target, executable: stub, prompt })
    const runResult = await run(realSchedx, ["run", id, "--json"])
    assert.equal(runResult.exitCode, 0, runResult.stderr)
    const output = await scheduler.log(id)
    const argvLine = output.split("\n").find((line) => line.startsWith("{"))
    assert.ok(argvLine, output)
    assert.deepEqual(JSON.parse(argvLine).args, openCodeArgv(stub, target, prompt).slice(1))
    const state = await scheduler.snapshot()
    assert.equal(state.jobs?.find((job) => job.id === id)?.lastStatus, "success")
  }
})
