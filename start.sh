#!/usr/bin/env bash
# Start devops-hub on this Mac. Works from any folder.
#   ./start.sh                 build what changed, run the release daemon (it serves the UI)
#   ./start.sh --dev           debug daemon in the background + Vite dev server
#   ./start.sh --help          usage
# Other arguments are passed to the daemon: --port, --data-dir, --ui-dir.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BACKEND="$ROOT/backend"
FRONTEND="$ROOT/frontend"
DEFAULT_PORT=7788   # daemon default; the Vite dev proxy also points here
DEV_UI_PORT=5173

usage() {
  cat <<'EOF'
Usage:
  ./start.sh [daemon args...]        build if needed, run the daemon
                                     UI: http://127.0.0.1:<port>/
  ./start.sh --dev [daemon args...]  debug daemon in the background + Vite dev server
                                     UI: http://localhost:5173/ (Ctrl+C stops both)
  ./start.sh --help                  show this help

Daemon args (passed through): --port <port>, --data-dir <folder>, --ui-dir <folder>.
Stopping the daemon does not stop the services it manages; they are found again on start.
EOF
}

die() {
  echo "start.sh: $*" >&2
  exit 1
}

need() {
  command -v "$1" >/dev/null 2>&1 || die "'$1' is not installed. Install it first: $2"
}

# Port the daemon will listen on: --port N wins, then DEVOPS_HUB_PORT, then 7788.
port_from_args() {
  local port="" prev="" arg
  for arg in "$@"; do
    if [ "$prev" = "--port" ]; then port="$arg"; fi
    prev="$arg"
  done
  echo "${port:-${DEVOPS_HUB_PORT:-$DEFAULT_PORT}}"
}

# True when something is listening on the TCP port.
port_listening() {
  lsof -nP -iTCP:"$1" -sTCP:LISTEN >/dev/null 2>&1
}

ensure_frontend_deps() {
  local modules="$FRONTEND/node_modules"
  if [ ! -d "$modules" ] \
    || [ "$FRONTEND/package.json" -nt "$modules" ] \
    || [ "$FRONTEND/pnpm-lock.yaml" -nt "$modules" ]; then
    echo "Installing frontend dependencies (pnpm install)..."
    (cd "$FRONTEND" && pnpm install)
    # pnpm may leave the folder's time unchanged; mark it so the next start skips install.
    touch "$modules"
  fi
}

# True when the built UI is missing or older than its sources.
ui_is_stale() {
  local stamp="$FRONTEND/dist/index.html"
  [ -f "$stamp" ] || return 0
  [ -n "$(find "$FRONTEND/src" "$FRONTEND/index.html" "$FRONTEND/package.json" \
    "$FRONTEND/pnpm-lock.yaml" "$FRONTEND/vite.config.ts" "$FRONTEND"/tsconfig*.json \
    -newer "$stamp" -print -quit 2>/dev/null)" ]
}

build_ui() {
  if ui_is_stale; then
    ensure_frontend_deps
    echo "Building the web UI (pnpm build)..."
    (cd "$FRONTEND" && pnpm build)
  else
    echo "Web UI is up to date."
  fi
}

run_release() {
  need cargo "https://rustup.rs"
  need pnpm "npm install -g pnpm"
  build_ui
  echo "Building the daemon (cargo build --release)..."
  (cd "$BACKEND" && cargo build --release -p hub-daemon)
  echo "Open http://127.0.0.1:$(port_from_args ${DAEMON_ARGS[@]+"${DAEMON_ARGS[@]}"})/"
  exec "$BACKEND/target/release/hub-daemon" ${DAEMON_ARGS[@]+"${DAEMON_ARGS[@]}"}
}

run_dev() {
  need cargo "https://rustup.rs"
  need pnpm "npm install -g pnpm"
  ensure_frontend_deps

  local port
  port="$(port_from_args ${DAEMON_ARGS[@]+"${DAEMON_ARGS[@]}"})"
  if [ "$port" != "$DEFAULT_PORT" ]; then
    echo "start.sh: warning: the Vite proxy points at 127.0.0.1:$DEFAULT_PORT; the dev UI will not reach a daemon on port $port." >&2
  fi
  need lsof "it ships with macOS"
  if port_listening "$port"; then
    die "port $port is in use — another hub-daemon? stop it first"
  fi

  echo "Building the debug daemon (cargo build -p hub-daemon)..."
  (cd "$BACKEND" && cargo build -p hub-daemon)

  # The debug binary is started directly (not via cargo run) so that the PID we
  # stop on exit is the daemon itself. daemon_pid is script-level (not local) so the
  # EXIT trap still sees it after run_dev has returned (e.g. Vite quit with "q").
  daemon_pid=""
  cleanup() {
    trap - EXIT
    if [ -n "$daemon_pid" ] && kill -0 "$daemon_pid" 2>/dev/null; then
      echo "Stopping the daemon..."
      kill -TERM "$daemon_pid" 2>/dev/null || true
      wait "$daemon_pid" 2>/dev/null || true
    fi
  }
  trap cleanup EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM

  "$BACKEND/target/debug/hub-daemon" ${DAEMON_ARGS[@]+"${DAEMON_ARGS[@]}"} &
  daemon_pid=$!
  echo "Daemon starting in the background (pid $daemon_pid), waiting for port $port..."

  # Wait until the daemon listens; stop with its own error if it exits first.
  local waited=0
  while ! port_listening "$port"; do
    if ! kill -0 "$daemon_pid" 2>/dev/null; then
      local status=0
      wait "$daemon_pid" || status=$?
      die "the daemon exited at startup (status $status); see the error above"
    fi
    if [ "$waited" -ge 30 ]; then
      die "the daemon did not listen on port $port within 15 s"
    fi
    sleep 0.5
    waited=$((waited + 1))
  done
  kill -0 "$daemon_pid" 2>/dev/null || die "the daemon exited right after starting; see the error above"

  echo "Daemon is listening on port $port."
  echo "Open http://localhost:$DEV_UI_PORT/"
  (cd "$FRONTEND" && pnpm dev)
}

DEV=0
DAEMON_ARGS=()
for arg in "$@"; do
  case "$arg" in
    --help|-h) usage; exit 0 ;;
    --dev) DEV=1 ;;
    *) DAEMON_ARGS+=("$arg") ;;
  esac
done

if [ "$DEV" = 1 ]; then
  run_dev
else
  run_release
fi
