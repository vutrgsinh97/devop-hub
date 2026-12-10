// Mirrors the JSON of the background service API.

export interface Workspace {
  id: string;
  name: string;
  sources: Source[];
  /** Environment of every service of the workspace; a service's own `env` wins. */
  sharedEnv: Record<string, string>;
  /** Names of the shared secrets. Their values are never sent back. */
  secretEnvKeys: string[];
  /** Whether jobs wait for the user's approval before they are queued. */
  needsApproval: boolean;
}

export type JobKind = "run" | "build";

export type JobState =
  | "awaiting_approval"
  | "queued"
  | "preparing"
  | "ready"
  | "ending"
  | "done"
  | "failed"
  | "rejected"
  | "cancelled"
  | "timed_out";

/** A request of an agent to build or run a ticket's code. Times are ms since the epoch. */
export interface Job {
  id: string;
  workspaceId: string;
  ticket: number;
  agent: string | null;
  kind: JobKind;
  repos: { repo: string; worktree: string }[];
  /** Ids of the services it acts on. */
  services: string[];
  state: JobState;
  /** Why it failed or was rejected, or why it was cancelled by the hub. */
  reason: string | null;
  createdAt: number;
  startedAt: number | null;
  readyAt: number | null;
  /** When a ready job times out. */
  expiresAt: number | null;
  endedAt: number | null;
  builds: (BuildResult & { serviceId: string; name: string })[];
  /** Services whose shared copy it stopped and starts again at its end. */
  stoppedShared: string[];
  /** Services it has started from the run folder and not stopped yet. */
  started: string[];
  /** What could not be put back at its end. */
  restoreErrors: string[];
}

/** What saving the shared env changes. */
export interface SharedEnvChange {
  /** All plain values. */
  env: Record<string, string>;
  /** New and replaced secret values, by name. */
  secrets: Record<string, string>;
  /** Names of secrets to remove. */
  removed: string[];
}

/** A variable being edited; the id keeps its inputs stable when a row is removed. */
export interface EnvEntry {
  id: number;
  key: string;
  value: string;
}

export interface Source {
  id: string;
  name: string;
  /** Absolute folder path, git or not. */
  path: string;
  /** Computed by the service: branch name, short sha when detached, null without git. */
  branch: string | null;
  services: Service[];
}

/** The Git state of a source's repository, as of the last fetch for ahead and behind. */
export interface GitStatus {
  branch: string;
  detached: boolean;
  upstream: string | null;
  ahead: number;
  behind: number;
  /** Changed and untracked files. */
  changes: number;
}

/** A branch a source can check out; `remote` ones exist only on origin. */
export interface GitBranch {
  name: string;
  remote: boolean;
  current: boolean;
}

/**
 * Git status by id. A source is null without a repository; a service is listed only when it
 * has a repository of its own.
 */
export interface GitStatuses {
  sources: Record<string, GitStatus | null>;
  services: Record<string, GitStatus | null>;
}

/** What a Git action works on: a source's repository or a service's own one. */
export interface GitTarget {
  kind: "source" | "service";
  id: string;
  /** For messages. */
  name: string;
}

/** A hub service whose folder is inside a worktree. */
export interface WorktreeService {
  id: string;
  name: string;
  status: ServiceStatus;
  ports: number[];
  /** Not in the listing: the page takes it from the runtimes. */
  heldBy?: ServiceRuntime["heldBy"];
}

/** Who made a worktree, as far as the hub's records and its path tell. */
export type WorktreeOrigin = "main" | "hub" | "claude" | "agent" | "other";

export interface Worktree {
  path: string;
  /** Short commit id; empty for a bare repository. */
  head: string;
  /** Null when detached or bare. */
  branch: string | null;
  detached: boolean;
  locked: boolean;
  /** Git can no longer find its folder. */
  prunable: boolean;
  isMain: boolean;
  /** Null if it cannot be read. */
  status: GitStatus | null;
  origin: WorktreeOrigin;
  ticket: number | null;
  /** Where the ticket number comes from: the hub's record, or a guess from a name. */
  ticketSource: "record" | "branch" | "folder" | null;
  /** The label given when the hub created it. */
  agent: string | null;
  /** When the hub created it, in seconds since the Unix epoch. */
  createdAt: number | null;
  /** Of the HEAD commit, in seconds since the Unix epoch. */
  lastCommitAt: number | null;
  services: WorktreeService[];
  /** Why removing it would be refused. */
  removeBlocked: string | null;
}

export interface WorktreeRepo {
  /** The main worktree. */
  root: string;
  /** It is the repository of a source or of a service. */
  fromSource: boolean;
  /** It is on the watch list. */
  watched: boolean;
  /** Why its worktrees could not be listed. */
  error: string | null;
  worktrees: Worktree[];
}

/** The record of a worktree the hub created that is no longer there. */
export interface GoneWorktree {
  path: string;
  /** The main worktree of its repository. */
  repo: string;
  ticket: number;
  agent: string | null;
  base: string;
  /** In seconds since the Unix epoch. */
  createdAt: number;
}

export interface WorktreeListing {
  repos: WorktreeRepo[];
  gone: GoneWorktree[];
}

export type TaskSourceName = "gitlab" | "redmine";

/** What I am to a GitLab merge request. */
export type MrRole = "author" | "reviewer" | "assignee";

/** Whose open merge requests are watched. */
export type MrRoles = Record<MrRole, boolean>;

/** A source of the Tasks menu: its settings and the state of its news. */
export interface TaskSource {
  source: TaskSourceName;
  enabled: boolean;
  /** GitLab only. */
  host?: string;
  /** GitLab only. */
  roles?: MrRoles;
  /** Redmine only, like `tokenSet`. The token itself is never sent back. */
  url?: string;
  tokenSet?: boolean;
  /** Milliseconds since the epoch; absent before the first successful refetch. */
  lastRefetchAt?: number;
  lastError?: string;
  unseen: number;
}

export interface TaskItem {
  id: string;
  source: TaskSourceName;
  kind: "review" | "status" | "comment" | "issue" | "pipeline";
  /** Of the merge request or issue. */
  title: string;
  reason: string;
  url: string;
  project: string;
  actor?: string;
  /** GitLab only. */
  role?: MrRole;
  occurredAt: number;
  seenAt?: number;
}

/** A saved item as listed. */
export interface ListedTaskItem extends TaskItem {
  /** Whether its card is hidden. */
  hidden: boolean;
}

export interface RedmineParent {
  id: number;
  /** Empty when Redmine did not show the parent. */
  subject: string;
  tracker?: string;
}

/** What a card or a search result says about an issue. */
export interface RedmineIssueInfo {
  id: number;
  url: string;
  subject: string;
  project: string;
  tracker?: string;
  status?: string;
  priority?: string;
  assignee?: string;
  parent?: RedmineParent;
  /** Only the beginning, as written. */
  description?: string;
  /** `YYYY-MM-DD`. */
  dueDate?: string;
  updatedOn: number;
}

/** A saved Redmine issue with its items. Without a refetch since it was saved, only the basics. */
export interface RedmineIssue extends RedmineIssueInfo {
  newNotes: number;
  /** Who wrote the new notes, each once. */
  newNoteAuthors: string[];
  hidden: boolean;
  items: TaskItem[];
}

/** One issue in full, read from Redmine when asked for. Dates are `YYYY-MM-DD`. */
export interface RedmineIssueDetails {
  id: number;
  subject: string;
  project: string;
  author: string;
  createdOn: number;
  updatedOn: number;
  tracker?: string;
  status?: string;
  priority?: string;
  assignee?: string;
  category?: string;
  targetVersion?: string;
  parent?: RedmineParent;
  startDate?: string;
  dueDate?: string;
  doneRatio?: number;
  estimatedHours?: number;
  /** All of it, as written. */
  description?: string;
  notes: RedmineNote[];
}

export interface RedmineNote {
  id: number;
  author: string;
  createdOn: number;
  text: string;
  isNew: boolean;
}

export interface ServiceInfo {
  version: string;
  port: number;
  dataDir: string;
}

export interface Service {
  id: string;
  name: string;
  /** Absolute path, inside the source folder. */
  cwd: string;
  run: string;
  build?: string;
  env?: Record<string, string>;
  /** Computed by the service: set only when in another repository than the source. */
  branch: string | null;
}

export type ServiceStatus =
  | { state: "stopped" | "starting" | "running" | "stopping" | "building" }
  | { state: "exited"; code?: number; signal?: string };

export interface BuildResult {
  ok: boolean;
  code?: number;
  signal?: string;
  interrupted?: boolean;
  finishedAt: number;
}

export interface ServiceRuntime {
  status: ServiceStatus;
  pid?: number;
  ports: number[];
  cpuPercent: number;
  ramMb: number;
  /** Separate from the status: a failed build leaves the process as it was. */
  lastBuild?: BuildResult;
  /** When the process was last started by Run or Restart (ms since epoch); absent if never. */
  lastRunAt?: number;
  /** The job that holds the service: it can be stopped, which fails the job, not started. */
  heldBy?: { jobId: string; ticket: number };
}

/** An event recorded by the service, also while no page is open. */
export interface ProcessNotification {
  id: string;
  kind: "service_exited" | "build_failed" | "job_awaiting_approval";
  /** Empty for a job. */
  serviceId: string;
  /** `#<ticket>` for a job. */
  serviceName: string;
  workspaceId: string;
  /** Of a job only, like `ticket`. */
  jobId?: string;
  ticket?: number;
  /** How the service or the build command ended. */
  detail: { code?: number; signal?: string } | null;
  createdAt: number;
  /** Null while unread. */
  readAt: number | null;
}

export interface LogLine {
  id: number;
  text: string;
}

/** The log of the one service the event stream follows. */
export interface ServiceLog {
  serviceId: string;
  lines: LogLine[];
}

export type ServiceAction = "run" | "stop" | "restart" | "build" | "buildRestart";

/** A service as edited in the forms: `cwd` is relative to the source folder. */
export interface ServiceDraft {
  name: string;
  cwd: string;
  run: string;
  build: string;
  env: EnvEntry[];
}

/** What a saved service has beyond the form fields. */
export type SavedService = Pick<Service, "id">;

/** A row of "Edit services"; `saved` is missing for a new one. */
export type EditedService = ServiceDraft & { saved?: SavedService };

export interface SourceDraft {
  path: string;
  services: ServiceDraft[];
}
