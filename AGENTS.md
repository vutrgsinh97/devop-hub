# AGENTS.md

Rules for agents working in this repo.

## Layout
- `backend/`: Rust workspace (crates hub-core, hub-discovery, hub-supervisor, hub-git,
  hub-tasks, hub-daemon).
- `frontend/`: Vite + React + TypeScript (strict).
- `docs/notes.md`: product notes and decisions. Read it before changing scope.

## Scope
- v0.0.3 = v0.0.1 (workspaces, sources and their processes) + v0.0.2 basic Git per source:
  status, fetch, checkout of an existing branch, pull fast-forward only + a Tasks menu that
  reads news from GitLab and Redmine (see docs/notes.md).
- The git CLI runs only in hub-git. It may also run `git worktree list`; `git check-ignore`;
  `git fetch` followed by `git worktree add` of a new folder (no force), triggered by an API
  call, which agents may make; and a guarded `git worktree remove` triggered by the user or an
  API call. A job may fetch in the main checkout of a support repo, and pull it fast-forward only
  if it is on uat and clean. No other Git writes.
- The hub may link `node_modules` and copy ignored `.env*` files into worktrees it made,
  without overwriting. It may also append the link paths to the repo's local
  `.git/info/exclude` (append only). No Git writes beyond those listed.
- Jobs: agents may start and stop services only through jobs (`/api/jobs`). The hub runs
  `rsync` into run folders (`_run/<repo folder>`) only. There it links `node_modules`, or, if the folder has a
  `pnpm-lock.yaml`, runs `pnpm install --offline --frozen-lockfile` (in run folders only).
- glab runs only in hub-tasks, GET requests only. Nothing is written to GitLab or Redmine.
- The app's own API has no token; source secrets are kept only in the macOS Keychain.
- Tests never reach a real GitLab or Redmine server or the real Keychain.
- Clients (the web UI, later a macOS notch app) only display; rules shared by clients live in the daemon (docs/notes.md "Architecture rework").

## Verify commands
- Backend (in `backend/`): `cargo build`, `cargo fmt --check`,
  `cargo clippy --all-targets -- -D warnings`, `cargo test`.
- Frontend (in `frontend/`): `pnpm install`, `pnpm gen:api` leaves no diff in `contract/` and
  `src/api/schema.ts`, `pnpm typecheck`, `pnpm build`.

## Toolchain
- Rust version is pinned by `backend/rust-toolchain.toml` (1.100.1). Do not change it
  without the user's approval.

## Git
- Do not run `git init` or make commits without the user's explicit approval.
