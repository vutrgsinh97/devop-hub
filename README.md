# devops-hub

A web app to manage project processes on this Mac: a Rust background service keeps and
controls the processes, and a React web UI lets you look at them and press the buttons.
v0.0.1 lets you create workspaces, add source folders and manage their processes (run, stop, restart, build,
live logs, PID, port, CPU, RAM). v0.0.2 adds basic Git per source: changes and
ahead/behind, fetch, checkout of an existing branch, pull (fast-forward only). Localhost only.

## Layout

```
devops-hub/
  backend/        Rust workspace (pinned to Rust 1.100.1 by rust-toolchain.toml)
    crates/
      hub-core/        data model and registry
      hub-discovery/   suggests run/build commands for a folder
      hub-supervisor/  process groups, logs, metrics
      hub-git/         Git status and fetch/checkout/pull (git CLI)
      hub-daemon/      background service (binary)
  frontend/       Vite + React + TypeScript (strict) web UI
  docs/notes.md   product notes (scope, decisions)
```

## Run

Run these from the repo root (first run installs and builds what is needed):

```bash
./start.sh
```

Builds the UI and the daemon, then serves the app at http://127.0.0.1:7788/.

```bash
./start.sh --dev
```

Debug daemon in the background and the Vite dev server at http://localhost:5173/. Ctrl+C stops both.

Options such as `--port 7790` are passed to the daemon. Run `./start.sh --help` for usage.

## Dev commands

```bash
cd backend && cargo run -p hub-daemon
```

```bash
cd frontend && pnpm dev
```

Product notes and scope: [docs/notes.md](docs/notes.md).
