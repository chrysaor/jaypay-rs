# AGENTS.md

[CLAUDE.md](CLAUDE.md) holds the rules of this repository for every agent: the workflow, the code rules, the documents and the dependencies. Read it first. The rules of a review that belong to one folder are in [backend/AGENTS.md](backend/AGENTS.md), [deploy/AGENTS.md](deploy/AGENTS.md) and [infra/terraform/AGENTS.md](infra/terraform/AGENTS.md).

## Code Review Rules

JayPay moves money between services that each run as several instances. Review a change as if two instances run it at once, any call is repeated, and any process stops between two statements.

Report a finding with the order of events that leads to the wrong result, such as which request, crash or second instance comes when. Leave out style and what `make verify` already checks.

For a change of a route, an identity, a query, a key, personal data, a site or a workflow, ask the questions of [SECURITY.md](SECURITY.md#review-of-a-change) too.

### Environment variables and secrets

- A service reads its configuration once at start and refuses to start when a required value is missing or malformed. Report a new variable that falls back to a guess, or that fails only when the first request needs it. Safe path: the readers of `backend/libs/common/src/config.rs`.
- A default is safe for production. A switch that opens an unfinished or risky path is off when nobody sets it, and a missing secret is an error, never an empty string.
- A secret value reaches no log, error, metric, trace, flow step, URL, command line argument, image layer or CI output, and `Debug` of a type that holds one does not print it.
- A secret comes through an environment variable from a Secret or `.env`, never through a ConfigMap or the plain `env` of a chart. OWASP and Kubernetes prefer a mounted file. This repository chose environment variables, so do not report that choice, but report a child process that inherits a secret it does not need.
- A new key that seals or signs stored data says how it is rotated. Report one whose replacement makes stored data unreadable without a written way out.
- Everything a site sends to the browser is public, the values `frontend/site.conf.template` fills in included. Report a secret among them.
