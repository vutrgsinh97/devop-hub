# devops-hub: notes and plan (DRAFT)

- Created: 2026-12-04, from a planning session in dev-workbench-web.
- Status: v0.0.1 done (2026-12-06). v0.0.2 (basic Git) done (2026-12-07, commit 2a4cf3e + UI follow-ups). Agent access moved to backlog (user, 2026-12-07). v0.0.3 = Tasks (GitLab + Redmine): built and reviewed 2026-12-07, live-checked on the user's daemon (Redmine card rework in progress), not committed.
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

### v0.0.3 — Tasks: GitLab and Redmine (user, 2026-12-07)
- A "Tasks" menu with one tab per source. Refetch lists what is new. The first refetch looks back 7 days.
- Seen only marks read (row not bold, count drops); seen rows stay listed and are deleted 30 days later.
  Hide is a separate button per card (MR or issue): it marks the card seen and hides it; the card comes
  back when a new row (or, for Redmine, a new note) arrives. "Show hidden" lists hidden cards with Unhide.
- GitLab through the logged-in glab CLI: new comments on my MRs (not my own, not system notes) and the
  pipeline status of my open MRs (head pipeline passed, failed or canceled) (user, 2026-12-07).
  "My MRs" are open ones only (drafts included) where I am author, reviewer or assignee; pipeline rows for
  every role (user, 2026-12-10). One "Review requested" row when an MR newly lists me as reviewer; the roles
  can be switched off in the GitLab settings, all on by default; news rows only, no MR list (user, 2026-12-10).
- Redmine through an API token kept in the macOS Keychain: issues I am assigned to, wrote or watch:
  new issues (not ones I created), status changes (not my own changes), and an older issue newly
  assigned to me ("Assigned to you"). Comments are not listed as rows: a card shows "N note mới" and
  who wrote them (notes by others since last read); the notes text is fetched only when the user opens
  the issue (user, 2026-12-07).
- Redmine list: one short card per issue (parent, #id + subject, status, deadline, new notes). Clicking
  opens a right drawer: Info tab (fields as on the Redmine issue page: Added by/Updated, status,
  priority, assignee, category, target version, start/due date, % done, estimated time, description,
  activity rows) and Notes tab (user, 2026-12-07). Description and notes are rendered as Markdown
  (no raw HTML); images are shown as links, not loaded; only full web addresses open in a new tab
  (user, 2026-12-07).
- Unread Redmine card (new notes by others or an unseen row): a blue dot before #id + title instead of a bold title
  (user, 2026-12-08; GitLab rows unchanged for now).
- Cards already listed get their issue info by a batched read (backfill); older notes count as read.
- Redmine search (user, 2026-12-08): typing filters the saved cards (subject, number, parent's number and
  subject; case and accents ignored). Enter asks Redmine itself: a number shows that issue and its children,
  text searches subjects (50 last updated); subtasks open level by level. Nothing found is saved.
- Subtasks under saved Redmine cards (user, 2026-12-08): ▸ reads them live, level by level; hidden on cards of a
  previously connected server (user, 2026-12-08). Shown on every other card without prefetch (default, accepted with the plan).
- "Copy for agent" (cards and Redmine drawer) copies a short prompt (title, link, what is new) to the
  clipboard for the user to paste; it gives agents no access (user, 2026-12-07); marks nothing seen (default, accepted with the plan).
- Auto refetch (user, 2026-12-07): only while the page is open, a source is refetched when its last
  refetch is 10 minutes old, and news found that way are shown as a macOS notification (allowed with
  "Bật thông báo" on the Tasks page). The Refetch button does not notify. After a failed automatic
  refetch, that source is tried again automatically only 10 minutes later (user, 2026-12-07).
- Known limits: devops-hub only reads (nothing is written to GitLab or Redmine); approvals
  are not tracked; Redmine @mentions are not covered; nothing is refetched or notified with the page
  closed. No notification for more notes on an unread Redmine issue, or maybe if marked seen mid-refetch.

### Notification bell (user, 2026-12-08)
- A bell in the top bar; badge = Tasks unseen + unread process events. Its menu lists one row per Tasks source with
  news ("Redmine: 3 tin mới" → opens that tab) and one row per process event (→ marks it read, opens the service drawer);
  "Đánh dấu đã đọc tất cả" for process events; "Không có thông báo" when empty; "Bật thông báo" while not yet answered.
- Process events are recorded by the daemon even with the page closed: a service that exits on its own (not a Stop)
  and a failed build (interrupted builds skipped). Kept in notifications.json (last 200, 7 days); SSE `notification`;
  GET /api/notifications, POST /api/notifications/read.
- macOS notification for each new process event while the page is open; clicking it marks it read and opens the drawer.
- Known limits: no notification when a service adopted after a daemon restart dies (ends as Stopped), or when it dies
  during a Build + Restart whose build succeeds; no macOS banner for an event that arrives while the event stream
  reconnects (still in the bell); two open tabs may give two banners. No port-conflict detection.

### Env and shared secrets (oneBrain stack issues)
- Shared env per workspace with secrets in the Keychain (user, 2026-12-08, accepted with the plan): env of each service
  is editable in the UI; a workspace has plain shared values (saved in workspaces.json) and secrets (only the name is
  saved; the value is in the Keychain and never sent back). Order: daemon env < shared < secrets < service env. A secret
  that cannot be read refuses run, restart and build.
- Stale Maven jars are handled by changing the run strings by config only, no code (user, 2026-12-08, accepted with the plan).
- A worktree is added as its own source; no per-run cwd override (user, 2026-12-08, accepted with the plan).

### Worktrees (stage 1)
- The source's Git menu lists the worktrees of its repositories, with status, a ticket number guessed from a
  `_wt-<digits>[-suffix]` folder name and the hub services inside; the user can remove one by a click. Agents get no
  new access (user, 2026-12-08, accepted with the plan). Changed by stage 2 below: agents may now create and remove
  worktrees through the API (user, 2026-12-08).
- Removal is `git worktree remove` without `--force`; refused for the main or a locked worktree, with changes, with a
  detached HEAD that no ref contains, or while a hub service inside runs or builds. Ignored files such as a copied
  `.env` are deleted for good (user, 2026-12-08, accepted with the plan).
- Removal is also refused when another worktree of the same repository lies inside its folder (review fix, user
  "F1 F2 F3 F5", 2026-12-08).
- The ticket number links to the issue page when a Redmine server is connected in Tasks, else it is plain text
  (user, 2026-12-08, accepted with the plan).
- Hub service entries inside a removed worktree stay as they are (user, 2026-12-08, accepted with the plan).

### Worktrees menu (replaces the entry in the source's Git menu)
- A Worktrees menu with its own page shows the worktrees agents made, to watch them and remove forgotten ones
  (user, 2026-12-08, accepted with the plan). "The hub never creates worktrees" no longer holds: stage 2 below changed
  it, agents now ask the hub to create one (user, 2026-12-08).
- It covers the repositories of all sources plus a watch list the user fills on the page, saved in
  worktree-repos.json; no folder is scanned for repositories (user, 2026-12-08, accepted with the plan).
- Origin tag from the path only: `.claude/worktrees/` = Claude app, `_wt-<digits>[-suffix]` = Agent with its ticket,
  else Other (user, 2026-12-08, accepted with the plan). Changed by stage 2 below: not from the path only, a worktree
  the hub created is tagged Hub from its record (user, 2026-12-08).
- No link to Claude sessions: nothing under ~/.claude or ~/.codex is read for it (user, 2026-12-08, accepted with the
  plan).
- No "ticket closed" hint from Redmine (user, 2026-12-08, accepted with the plan).

### Worktrees (stage 2)
Agents ask the hub for a worktree per ticket (user, 2026-12-08, locked with defaults 1a-4a). This gives agents the
create and remove calls below; the rest of agent access stays in the backlog.
- `POST /api/worktrees` with `{repo, ticket, base, branch?, agent?}`. `repo` is the main worktree of a source's or a
  watched repository; `ticket` is digits; `base` must resolve to a commit; without `branch` the worktree is detached,
  with it a new branch is made (refused if it exists locally or on origin); `agent` is a label of at most 100
  characters. Answers 201 with the worktree as listed, including its `path`.
- Folder (1a): `<parent of the main worktree>/_wt-<ticket>/<main worktree folder name>`. It must not exist, and
  `_wt-<ticket>` must not itself be a checkout. No `--force`.
- Refusals added in the code beyond the plan (user, 2026-12-08): the folder would be inside a checkout (409); the new
  branch exists only on origin (409); the new branch name already resolves to something, such as `origin/uat` or `@`
  (400); git already has a worktree registered at the folder, also a prunable one (409).
- The hub runs `git fetch` first; if that fails nothing is created (2a).
- No token, like the rest of the API: any local process can create and remove (3a).
- Nothing is done for node_modules (4a). Changed by stage 3a below.
- Record: `worktree-records.json` in the data folder (path, repo, ticket, agent, base, createdAt). Dropped when the
  worktree is removed through the hub; if it vanished another way it is listed in `gone` of `GET /api/worktrees`.
- Removal is `POST /api/worktrees/remove {path}` with every stage-1 guard; agents use it when the ticket is done.
- The page groups by ticket (default) or repo. Ticket = the record, else `#<n>` in the branch name, else `_wt-<n>` in
  the folder name or the one around it, else "No ticket".
- Example for agents (the daemon's address is in README.md):

```bash
curl -sS -X POST http://127.0.0.1:7788/api/worktrees \
  -H 'Content-Type: application/json' \
  -d '{"repo":"/path/to/repo","ticket":"1234","base":"origin/uat","agent":"coder-1234"}'
```

### Worktrees (stage 3a)
One worktree per ticket, ready to work in (user, 2026-12-10, accepted with the plan). The job queue for build and UI
checks is "Jobs (stage 3b)" below.
- `POST /api/worktrees` with `{repo, ticket, base, branch?, agent?, setup?}` gets or creates. If the hub made a worktree
  for the same repo and ticket and git still lists it, it answers 200 with it, in the same shape as the 201: nothing is
  fetched or added, and `base`, `branch` and `agent` of the request are not applied (user, 2026-12-10, accepted with the
  plan).
- If that worktree is no longer listed and `branch` exists locally, it fetches and checks that branch out again in the
  ticket's folder (no `-b`, no `--force`), keeps the record and answers 201. Without such a branch it creates from `base`
  as in stage 2 (user, 2026-12-10, accepted with the plan).
- A folder deleted by hand stays registered in git as prunable, so the request is refused (409) until someone runs
  `git worktree prune`; the hub does not run it.
- Setup (`setup`, default true; after a create and on a 200) fills only what is missing and never overwrites (user,
  2026-12-10, accepted with the plan): a link to each `node_modules` folder of the main worktree and a copy of each
  `.env*` file that git ignores there, where the folder around it exists in the new worktree. Not searched: `.git`,
  `node_modules`, build folders (`.next`, `target`, `build`, `dist`, `out`, `coverage`), other checkouts, and folders
  more than 6 levels down (technical defaults).
- The answer has `setup: [{path, kind: "link"|"copy"|"exclude", ok, error?}]`, `path` relative to the worktree. A
  failed step does not fail the request. File contents are never logged or answered.
- A repository that ignores `node_modules/` (with the slash) does not ignore the link. So for each link setup makes,
  the hub appends the path, anchored to the repository root (such as `/node_modules`), to the repository's local
  `info/exclude` in the git common folder, unless that line is there; other lines are never changed (user, 2026-12-10).
  A step with `kind: "exclude"` is answered only when that fails.
- Remove does not count a link that setup made, still pointing to the same folder of the main worktree, as a change
  (user, 2026-12-10); the hub unlinks it right before `git worktree remove` and links it again if that fails. Any other
  change still refuses Remove, as does anything else found where setup made a link, such as a real folder, although git
  ignores it. The record keeps which links setup made (`links`).
- After a Remove through the hub, asking for the same ticket with a `branch` that exists locally checks that branch out
  (no `-b`, no `--force`), 201 with a new record; a branch only on `origin` stays refused (user, 2026-12-10). The hub
  remembers the removed tickets in `worktree-removed.json` in the data folder.
- An ignored `.env*` file is copied only if git ignores that path in the new worktree too; otherwise the step is
  reported with `ok: false` and the reason (user, 2026-12-10).
- Two calls for the same repo and ticket at once: the second waits for the first and gets the same worktree, 200 (user,
  2026-12-10).
- A worktree that is being removed, or that git has locked as `initializing` (still being added, or left half made), is
  refused with 409 and gets no setup (user, 2026-12-10).
- `.npmrc` is not copied (user, 2026-12-10).
- Worktrees stay until the user clicks Remove or asks an agent to remove them (user, 2026-12-10).
- Accepted (user, 2026-12-10, review r3 R7): once a `node_modules` path is in `info/exclude`, Remove also deletes a
  link, file or folder there that the hub did not make (a link's target is kept), as with other ignored files.
  Something else than the hub's own link at a recorded link path refuses Remove and names the path.
- Since stage 3b (user, 2026-12-10, review r3 R9): a 200 with setup writes a missing exclude line of a recorded link
  again.

### Jobs (stage 3b)
Build, run and UI checks of a ticket wait in a queue; lint and typecheck run freely in the worktree.

Decisions (user, 2026-12-10, locked with the plan):
- `POST /api/jobs {workspaceId, ticket, agent?, kind: "run"|"build", repos: [{repo, worktree}], services?}`. `repo` is
  the main worktree, `worktree` the ticket's worktree of it. Without `services`: every saved service whose folder is in
  a listed repository. Also `GET /api/jobs?workspaceId=`, `GET /api/jobs/{id}`, `GET /api/jobs/{id}/wait` (answers
  when the job is `ready` or over, else after at most 10 min), `POST /api/jobs/{id}/done|cancel|approve` and
  `/reject {reason}`.
- States: `awaiting_approval`, `queued`, `preparing`, `ready`, `ending`, then `done`, `failed`, `rejected`,
  `cancelled` or `timed_out`.
- One job at a time per workspace, first come first served. Approval switch per workspace, on by default
  (`PUT /api/workspaces/{id}/approval {needsApproval}`). A job waiting for approval is also in the notification bell.
- Run folder per repository: `<parent of the main worktree>/_run/<main folder name>`. The ticket's worktree is copied
  into it, never copying or deleting `.git`, `node_modules`, `.next`, `target`, `build`, `dist`.
- `node_modules` of a run folder: if it has `pnpm-lock.yaml` at its root, the hub runs
  `pnpm install --offline --frozen-lockfile` there after the copy, on every job, with `COREPACK_ENABLE_NETWORK=0`, and
  removes the `node_modules` links earlier jobs left (never their targets) (user, 2026-12-10). Without that lockfile,
  `node_modules` is linked from the main worktree.
  Facts (tester, 2026-12-10, `sales-web-app`, Next 16.4.6): with a linked `node_modules` Turbopack answered 500; after
  the offline install it answered 200. First install 29.6 s (670 packages, none downloaded), rerun 0.6 s.
- Only files whose content differs are copied (`rsync -r -l -p --checksum --delete`), without their times, so a copied
  file is newer than earlier build output and is built again (user, 2026-12-10).
- Each job service is built and started from the same folder inside the run folder, with the same command and env, so
  the same port. `run`: the shared copy is stopped if it runs, then build, then run; `ready` when all run. `build`:
  build only, and the job ends by itself with the results.
- A `build` job does not stop or restart the shared copies; only `run` does (user, 2026-12-10).
- Each build of a job may take 20 min; past that the hub stops it and the job is `failed`. Cancel stops a running
  build too (user, 2026-12-10).
- At the end (done, cancel, 30 min after `ready`, or a failure) the job's services are stopped and the shared copies
  that ran before are started again; then the next job.
- A held service shows which job holds it; run, restart and build by hand are refused. Stop is allowed and fails the
  job.
- A service the user stopped with Stop or Stop workspace is not started again at the job's end; the job's other
  services are restored as before (user, 2026-12-10).
- Daemon restart: a job past `queued` is `failed` ("daemon restarted") and shared copies are not started again; queued
  and awaiting jobs stay.

Technical defaults (coder's choice, not asked of the user):
- A build job leaves out services without a build command, builds all the others even after a failure, and is `failed`
  if any build failed. A build that is stopped for taking too long ends the job at once.
- A build the hub stopped counts as interrupted, not as a failed build, so the bell says nothing of it.
- Cancel does not stop a build started by hand before the job: the job ends without waiting for it.
- A job service that exits on its own fails its job.
- Two jobs of different workspaces that share a repository do not run at once, as they would share its run folder.
- Nothing is copied into a run folder that is a link or a checkout.
- A folder of the run folder that stands where the ticket has a link is deleted before the copy.
- The install may take 10 min; a failed one fails the job with pnpm's last lines, before any shared copy is stopped.
  pnpm is run with the login shell, gets no service or workspace env, and its output is kept in
  `logs/<job id>.log` in the data folder, lines with a credential left out.
- After a daemon restart the hub stops what the failed job had started from the run folder; no job begins until then.
- Stop and Stop workspace also fail a job while it builds the service, or before the service has a process. A shared
  copy stopped by hand while a `build` job builds it is stopped once that build is ended.
- A job's final state counts even if `jobs.json` cannot be written then.
- The last 20 finished jobs of each workspace are kept, in `jobs.json` in the data folder.
- A job keeps its worktree from being removed until it is over. A workspace with a job under way cannot be removed;
  removing one cancels its waiting jobs.

#### Support repos
Repositories a test needs that have no diff run from the user's main checkout on the latest `uat`.

Decisions (user, 2026-12-10, locked with the plan):
- A `run` job takes `support: [{repo, services?}]`: `repo` is a main checkout, no worktree; without `services`, every
  service of the workspace in it. Answered 400: a repo in both `repos` and `support`, a support repo with no service of
  the workspace, `support` with `kind: build`, an unknown repo.
- Before anything is copied, every support repo is fetched and must be on `uat` (not detached), following
  `origin/uat`, with no changed or untracked file and no commit ahead. Otherwise the job is `failed` with the reason.
  The hub never switches its branch. Then `git pull --ff-only`.
- A running service is reused if a job last built and started it from the commit `HEAD` is on. Otherwise (stopped,
  unknown, or another commit) it is built, if it has a build command, then started or restarted. The commits are kept
  in `support.json` in the data folder.
- Support services are held while the job is active, `ready` waits for them too, and one that exits fails the job.
  At the job's end they are left running.
- A support build that fails or takes too long does not fail the job (user, 2026-12-11): that service gets outcome
  `build_failed` and a line in the job's `warnings`, is not held or waited for, and one that was running keeps the
  previous build; if its process died during that build, it is started again at once. A build stopped for taking
  too long is in the bell as a failed build. The diff repos go on, even if every support build failed.
- A job waits while another active job has its support repo, in `repos` or in `support`.
- Every failed job is in the notification bell with its reason; the row opens the Queue page.

Technical defaults (coder's choice, not asked of the user):
- A job also waits while its repo with a diff is a support repo of an active job.
- A support service keeps running while it is built. If the job is cancelled or fails before the service is started
  again and it is left without a process, it is started from the checkout without a build, unless the user stopped it.
- What a service was built from is forgotten when a job begins to build or start it, and recorded once it is started.

### Architecture rework: one daemon, many clients (user, 2026-12-10)
- The web UI is only one way to show the app; later clients: a macOS app shown in the MacBook notch
  (user: "làm 1 app gọi cho hiển thị ở Notch Macbook của anh thay vì a phải vào web như hiện tại"), later a phone.
- The daemon is the single source of truth: rules shared by all clients live in the daemon (allowed service
  actions, Tasks refetch timer, merged notice feed and unread counts, grouping task items into cards, worktree
  holds, saving env and secrets together). Clients keep display only: notice sentences, OS notifications,
  theme, sorting and grouping for display, local search filter, days left, form checks for instant feedback
  (the daemon still validates).
- API types are generated from the Rust types (one contract for every client); no hand-written copies.
- Tasks refetch and notifications need not run while no client is open (user, 2026-12-10: "Không").
- The daemon runs only on this Mac for one user; Tailscale only when a device other than this Mac connects
  (user, 2026-12-10).
- Steps: plan in reports/devops-hub/active/2026-12-10-architecture-rework/plan-arch-rework.md (phases 0–3,
  locked 2026-12-10). The notch app is a later, separate task.

### Agent access (backlog, no version set)
- TS SDK + code-mode MCP. Agents: read status, run/stop/restart/build, read logs, read Git info.
  No Git writes by agents. Changed by Worktrees (stage 2) above: agents may create and remove worktrees through the
  API, which runs `git fetch`, `git worktree add` and `git worktree remove` (user, 2026-12-08). Changed by Jobs (stage
  3b) above: agents may start and stop services, through jobs only (user, 2026-12-10).
- BACKLOG (user, 2026-12-07). Research on a chat box using the local Claude login: reports/devops-hub/active/2026-12-07-v003-agent-chat/.

### Later (user picks the order)
- Todo tab in Tasks: items the user adds by hand (user, 2026-12-07: after GitLab and Redmine).
- Docker, deploy, tracking/monitoring, terminal in app, own managing agent, more Git (commit, push, stash).
- Autostart at Mac login (launchd): only when the user says it is needed; not planned now.
- Notch app (macOS) as a client of the daemon (user, 2026-12-10); its own task after the architecture rework.
- Last of all: phone, as another client of the daemon (private network e.g. Tailscale; ask the user then).

## Technical defaults (main's choice, user may skip)
- Code-mode MCP: typed TypeScript SDK generated from Rust types; one MCP tool runs a short
  agent-written script against it. (Inference from the user's words; not confirmed.)
- Supervisor: process group per service, SIGTERM then SIGKILL on the whole tree, sysinfo metrics,
  state file so a restarted service can find running processes again.
- Rust workspace in backend/: hub-core (model, registry), hub-discovery, hub-supervisor,
  hub-daemon (axum + tokio, 127.0.0.1 only, REST + SSE); hub-git (git CLI) in v0.0.2; hub-tasks
  (GitLab via glab, Redmine REST, GET only) in v0.0.3.
- frontend/ (React + Vite + Tailwind + shadcn/ui in src/components/ui; to move to its own source later).
  sdk/ts and mcp/ belong to Agent access (backlog).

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
- Confirm the code-mode MCP reading (Agent access, backlog).
- How the phone connects (last version).
