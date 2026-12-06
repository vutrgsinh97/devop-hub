// Mirrors the JSON of the background service API.

export interface Workspace {
  id: string;
  name: string;
  sources: Source[];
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
}

/** What a saved service has beyond the form fields. */
export type SavedService = Pick<Service, "id" | "env">;

/** A row of "Edit services"; `saved` is missing for a new one. */
export type EditedService = ServiceDraft & { saved?: SavedService };

export interface SourceDraft {
  path: string;
  services: ServiceDraft[];
}
