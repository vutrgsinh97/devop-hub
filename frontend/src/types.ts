// What the API sends is generated from the daemon's types (`pnpm gen:api`) and only named
// here. The other types are the UI's own.
import type { components } from "./api/schema";

type Schemas = components["schemas"];

export type Workspace = Schemas["WorkspaceView"];

export type JobKind = Schemas["JobKind"];

export type JobState = Schemas["JobState"];

/** A request of an agent to build or run a ticket's code. Times are ms since the epoch. */
export type Job = Schemas["Job"];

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

export type Source = Schemas["SourceView"];

/** The Git state of a source's repository, as of the last fetch for ahead and behind. */
export type GitStatus = Schemas["GitStatus"];

/** A branch a source can check out; `remote` ones exist only on origin. */
export type GitBranch = Schemas["Branch"];

/**
 * Git status by id. A source is null without a repository; a service is listed only when it
 * has a repository of its own.
 */
export type GitStatuses = Schemas["Statuses"];

/** What a Git action works on: a source's repository or a service's own one. */
export interface GitTarget {
  kind: "source" | "service";
  id: string;
  /** For messages. */
  name: string;
}

/** A hub service whose folder is inside a worktree. */
export type WorktreeService = Schemas["ServiceInside"] & {
  /** Not in the listing: the page takes it from the runtimes. */
  heldBy?: ServiceRuntime["heldBy"];
};

/** Who made a worktree, as far as the hub's records and its path tell. */
export type WorktreeOrigin = Schemas["Origin"];

export type Worktree = Omit<Schemas["WorktreeView"], "services"> & {
  services: WorktreeService[];
};

export type WorktreeRepo = Omit<Schemas["RepoView"], "worktrees"> & { worktrees: Worktree[] };

/** The record of a worktree the hub created that is no longer there. */
export type GoneWorktree = Schemas["Record"];

export type WorktreeListing = Omit<Schemas["WorktreeListing"], "repos"> & {
  repos: WorktreeRepo[];
};

export type TaskSourceName = Schemas["SourceKind"];

/** What I am to a GitLab merge request. */
export type MrRole = Schemas["MrRole"];

/** Whose open merge requests are watched. */
export type MrRoles = Schemas["MrRoles"];

/** A source of the Tasks menu: its settings and the state of its news. */
export type TaskSource = Schemas["TaskSourceView"];

export type TaskItem = Schemas["TaskItem"];

/** A saved item as listed. */
export type ListedTaskItem = Schemas["ItemView"];

export type RedmineParent = Schemas["ParentIssue"];

/** What a card or a search result says about an issue. */
export type RedmineIssueInfo = Schemas["IssueInfo"];

/** A saved Redmine issue with its items. Without a refetch since it was saved, only the basics. */
export type RedmineIssue = Schemas["IssueCard"];

/** One issue in full, read from Redmine when asked for. Dates are `YYYY-MM-DD`. */
export type RedmineIssueDetails = Schemas["IssueDetails"];

export type RedmineNote = Schemas["Note"];

export type ServiceInfo = Schemas["Info"];

export type Service = Schemas["ServiceView"];

export type ServiceStatus = Schemas["ServiceStatus"];

export type BuildResult = Schemas["BuildResult"];

export type ServiceRuntime = Schemas["RuntimeView"];

/** An event recorded by the service, also while no page is open. */
export type ProcessNotification = Schemas["Notification"];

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
