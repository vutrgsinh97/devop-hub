# devops-hub: notes and plan (DRAFT)

- Created: 2026-12-04, from a planning session in dev-workbench-web.
- Status: v0.0.1 done (2026-12-06). v0.0.2 (basic Git) in progress (2026-12-06).
- Old task notes (history, reuse scan): ~/Documents/agent-home/reports/dev-workbench-web/active/2026-11-25-app-scope/

## Purpose (user's answers, 2026-12-04)
- A web app to manage processes on this Mac, first for the workspaces and source folders the user adds; later Docker.
- Needs: run/stop/restart, build, logs, port/CPU/RAM, plus basic Git: current branch, checkout uat,
  pull uat. User: Git is "để anh xem, thao tác khi agent làm sai".
- Agents (Claude, Codex) may use the app.
- Later: view on phone, Docker, deploy, tracking — a full devOps app.
- No App Store.

## Decisions (user, 2026-12-04)
- New, separate repo here; all code written new; do not port or scan old repos
  (dev-workbench-web, devtool-control).
- Long-term and stable → Rust background service + web UI (React + shadcn/ui-style components
  in the repo; design-system not used for now, user 2026-12-04).
- Own Rust process supervisor (not Process Compose).
- Agents connect through "MCP dạng viết code" (user's words), not classic one-tool-per-action MCP.
- After v0.0.1: switch to this app and remove the Processes tab from dev-workbench-web (separate task).
- Order: backend first, with a UI mockup in parallel for early review (user picked option b).
- Agents run/stop/restart/build only after the user allows it (on request or for a task
  that needs it). This is a workflow rule in the user's own skill set, not enforced by
  the app; the app only exposes the API. (user, 2026-12-04)

## Plain picture
- Một chương trình chạy nền trên Mac (Rust) giữ và điều khiển process.
- Web app trên trình duyệt để anh xem và bấm nút.
- Agent gọi vào cùng chương trình nền, nên anh và agent thấy cùng một trạng thái.
- Đóng trình duyệt thì process vẫn chạy.

## Versions (scope set by the user, 2026-12-04)
### v0.0.1 — workspaces, sources and processes on this Mac
- Create a workspace; add source folders (git or not, one or many from a parent folder);
  suggested run/build commands per source (Node, Maven); editable.
- Per service: Run, Stop, Restart, Build, Build + Restart; stop a whole workspace.
- Live logs; PID, port, CPU, RAM.
- Current branch per source, read-only (user, 2026-12-05: shown instead of the source path).
- Localhost only (no token in v0.0.1). The service is started by hand (no autostart).

### v0.0.2 — basic Git
- Git per source (current branch already shown in v0.0.1): dirty or clean, ahead/behind; Fetch, Checkout an existing branch
  (quick "uat" button), Pull (fast-forward only). Block checkout/pull when there are uncommitted changes.
- Also per service that is its own repo inside the source (user, 2026-12-06). Default order of
  services: with changes first, then last run (Run / Restart / Build + Restart), re-sorted on reload only.
- Known limits (accepted 2026-12-06): git never asks for a password (GIT_ASKPASS=true, ssh BatchMode),
  so a remote that needs an interactive password or a custom askpass fails fast; BatchMode is
  appended to the user's ssh command, so an unusual ssh command (shell operators, GIT_SSH only) may fail.

### v0.0.3 — agent access
- TS SDK + code-mode MCP. Agents: read status, run/stop/restart/build, read logs, read Git info.
  No Git writes by agents.

### Later (user picks the order)
- Docker, deploy, tracking/monitoring, terminal in app, own managing agent, more Git (commit, push, stash).
- Autostart at Mac login (launchd): only when the user says it is needed; not planned now.
- Last of all: phone (responsive UI, private network e.g. Tailscale; ask the user then).

## Technical defaults (main's choice, user may skip)
- Code-mode MCP: typed TypeScript SDK generated from Rust types; one MCP tool runs a short
  agent-written script against it. (Inference from the user's words; not confirmed.)
- Supervisor: process group per service, SIGTERM then SIGKILL on the whole tree, sysinfo metrics,
  state file so a restarted service can find running processes again.
- Rust workspace in backend/: hub-core (model, registry), hub-discovery, hub-supervisor,
  hub-daemon (axum + tokio, 127.0.0.1 only, REST + SSE); hub-git (git CLI) in v0.0.2.
- frontend/ (React + Vite + Tailwind + shadcn/ui in src/components/ui; to move to its own source later); sdk/ts and mcp/ in v0.0.3.

## Steps for v0.0.1 (after "Lock it in")
1. Repo skeleton, README, AGENTS.md. git init only after a separate approval.
2. UI mockup (static, clickable layout, no backend) for the user to review — in parallel with 3–5.
3. hub-core + hub-discovery + tests.
4. hub-supervisor + tests (real fixture processes, kill tree, restart and re-find).
5. hub-daemon API + live logs; loopback integration tests.
6. Real web UI wired to the API, based on the approved mockup.
7. Review worker pass; report to the user.

## Verify
- cargo test, cargo clippy -D warnings, pnpm typecheck/test for ui; end-to-end:
  add fixture source → run → logs → stop → kill tree checked.

## Open
- Resolved: basic Git actions in v0.0.2 = fetch, checkout, pull only (user, 2026-12-06).
- Confirm the code-mode MCP reading (v0.0.3).
- How the phone connects (last version).
