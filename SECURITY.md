# Security Policy

## Supported Versions

Until `1.0.0`, only the latest tagged release is supported for security fixes.

## Reporting a Vulnerability

Do not open a public issue for undisclosed security problems.

Report vulnerabilities through GitHub Security Advisories for this repository, or contact the maintainer privately if advisories are not yet enabled. Include:

- the affected version
- operating system and architecture
- reproduction steps
- impact assessment
- whether credentials, tokens, or arbitrary command execution are involved

## Security Notes

- `schedx` runs commands and agent binaries configured by the local user. Treat scheduled actions as trusted local code.
- webhook logs can contain remote server output. Do not schedule jobs against untrusted endpoints unless you are comfortable storing that output locally.
- direct release installers verify release checksums before installing.
- secrets in jobs (headers, environment variables, commands) are stored as plain text in `jobs.json`, which only you can read. Output, logs of schedx itself, and the dashboard hide them, as far as they can be recognized by name.

### The dashboard

Whoever can use the dashboard can run commands as you. Therefore:

- it runs only while `schedx dashboard` or `schedx daemon --dashboard` does, and listens on `127.0.0.1` unless you pass `--host`
- every API request needs a random token, sent in a header and never in a cookie, so other websites cannot act through your browser. The token is in `dashboard-token` in the data directory; delete the file and restart to replace it
- the browser is opened with a code that works once and expires, so that the token does not appear in the process list
- `schedx dashboard` talks to a dashboard that is already running only if that one holds a lock in your data directory, so another user's program on the same port never sees the token
- requests under another host name are refused, which defeats DNS rebinding
- all output is shown as text, and a strict content security policy forbids inline and foreign scripts

There is no encryption. To use it from another computer, prefer an SSH tunnel to `--host`.
