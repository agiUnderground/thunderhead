# Security Policy

## Supported versions

Only the latest release and the current `master` branch receive fixes.

## Reporting a vulnerability

Please **do not** open a public issue for security problems. Report them privately via
[GitHub private vulnerability reporting](https://github.com/agiUnderground/thunderhead/security/advisories/new).

Include what you can: the affected version or commit, the component (engine, HTTP/WS API,
disposable containers, Telegram bot, frontend), steps to reproduce, and an impact assessment.
Never include real API keys, bot tokens or personal data — redact them.

## Scope and expectations

Thunderhead is an experimental research project, **not production-grade software**. It drives a
desktop and can execute arbitrary actions by design (see the README warning): running it against a
machine you care about, or exposing its API / video stream / WebSocket to an untrusted network,
is outside the supported threat model. Reports about an installation that ignores the README's
precautions (e.g. an unauthenticated API exposed to the internet, or an unencrypted stream on a
public link) may be closed as out of scope.

In scope (examples): authentication or session bypass in the backend API, stored/reflected XSS in
the frontend, command injection through the engine or its tools, path traversal in artifact or
recording endpoints, secret disclosure from the encrypted config, privilege escalation in the
docker-controller, supply-chain issues in the release pipeline.
