# AGENTS.md

Rules for agents working in this repo.

## Layout
- `backend/`: Rust workspace (crates hub-core, hub-discovery, hub-supervisor, hub-daemon).
- `frontend/`: Vite + React + TypeScript (strict).
- `docs/notes.md`: product notes and decisions. Read it before changing scope.

## Scope
- v0.0.1 = workspaces, sources and their processes only (see docs/notes.md).
- No Git features except showing the current branch (read-only, from .git files, no git
  command), no agent access, no auth token in v0.0.1.

## Verify commands
- Backend (in `backend/`): `cargo build`, `cargo fmt --check`,
  `cargo clippy --all-targets -- -D warnings`, `cargo test`.
- Frontend (in `frontend/`): `pnpm install`, `pnpm typecheck`, `pnpm build`.

## Toolchain
- Rust version is pinned by `backend/rust-toolchain.toml` (1.100.1). Do not change it
  without the user's approval.

## Git
- Do not run `git init` or make commits without the user's explicit approval.
