import { OFFLINE_MESSAGE } from "@/appInfo";
import { toEntries, toEnv } from "@/env";
import { absoluteCwd, relativeCwd } from "@/sources";
import type {
  EditedService,
  GitBranch,
  GitStatus,
  GitStatuses,
  GitTarget,
  Job,
  ListedTaskItem,
  MrRoles,
  ProcessNotification,
  RedmineIssue,
  RedmineIssueDetails,
  RedmineIssueInfo,
  SavedService,
  Service,
  ServiceAction,
  ServiceDraft,
  ServiceInfo,
  ServiceRuntime,
  Source,
  SourceDraft,
  TaskSource,
  TaskSourceName,
  Workspace,
  WorktreeListing,
} from "@/types";

/** An answer of the background service that refuses the request. */
export class ApiError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.code = code;
  }
}

/** No answer from the background service at all. */
export class UnreachableError extends Error {
  constructor() {
    super(OFFLINE_MESSAGE);
  }
}

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export interface DirListing {
  path: string;
  /** Null at the home folder: nothing above it can be browsed. */
  parent: string | null;
  dirs: { name: string; isGitRepo: boolean }[];
}

export interface StopResult {
  stopping: string[];
  refused: { serviceId: string; message: string }[];
}

const actionPaths: Record<ServiceAction, string> = {
  run: "run",
  stop: "stop",
  restart: "restart",
  build: "build",
  buildRestart: "build-restart",
};

export function actionFromPath(path: string): ServiceAction | undefined {
  return (Object.keys(actionPaths) as ServiceAction[]).find((key) => actionPaths[key] === path);
}

export function eventsUrl(logServiceId: string | undefined): string {
  if (!logServiceId) return "/api/events";
  return `/api/events?logs=${encodeURIComponent(logServiceId)}`;
}

function parseJson(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    return undefined;
  }
}

function isErrorBody(body: unknown): body is { error: string; message: string } {
  return typeof body === "object" && body !== null && "error" in body && "message" in body;
}

type Method = "GET" | "POST" | "PUT" | "DELETE";

async function request<T>(method: Method, path: string, body?: unknown): Promise<T> {
  let response: Response;
  let text: string;
  try {
    response = await fetch(path, {
      method,
      headers: body === undefined ? undefined : { "Content-Type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    text = await response.text();
  } catch {
    throw new UnreachableError();
  }

  if (response.status === 204) return undefined as T;
  const answer = parseJson(text);
  if (response.ok && answer !== undefined) return answer as T;
  if (isErrorBody(answer)) throw new ApiError(answer.error, answer.message);
  // The service always answers in JSON: anything else on success or 5xx comes from the
  // dev proxy standing in for a service that is down.
  if (response.ok || response.status >= 500) throw new UnreachableError();
  throw new ApiError("http", `Request failed (HTTP ${response.status}).`);
}

export function listWorkspaces(): Promise<Workspace[]> {
  return request("GET", "/api/workspaces");
}

export function createWorkspace(name: string): Promise<Workspace> {
  return request("POST", "/api/workspaces", { name });
}

function workspacePath(workspaceId: string): string {
  return `/api/workspaces/${encodeURIComponent(workspaceId)}`;
}

function sourcePath(workspaceId: string, sourceId: string): string {
  return `${workspacePath(workspaceId)}/sources/${encodeURIComponent(sourceId)}`;
}

/** A service that is already saved keeps its id. */
function toService(
  root: string,
  draft: ServiceDraft,
  saved?: SavedService,
): Omit<Service, "id" | "branch"> & { id?: string } {
  return {
    ...saved,
    name: draft.name.trim(),
    cwd: absoluteCwd(root, draft.cwd),
    run: draft.run.trim(),
    build: draft.build.trim() || undefined,
    env: toEnv(draft.env),
  };
}

/** Replaces the plain shared values; secrets are saved one by one. */
export function saveSharedEnv(workspaceId: string, env: Record<string, string>): Promise<Workspace> {
  return request("PUT", `${workspacePath(workspaceId)}/env`, { env });
}

function secretPath(workspaceId: string, key: string): string {
  return `${workspacePath(workspaceId)}/secrets/${encodeURIComponent(key)}`;
}

/** Kept in the macOS Keychain; the value is never sent back. */
export function saveSecret(workspaceId: string, key: string, value: string): Promise<Workspace> {
  return request("PUT", secretPath(workspaceId, key), { value });
}

export function removeSecret(workspaceId: string, key: string): Promise<void> {
  return request("DELETE", secretPath(workspaceId, key));
}

export function renameWorkspace(workspaceId: string, name: string): Promise<Workspace> {
  return request("PUT", workspacePath(workspaceId), { name });
}

export function removeWorkspace(workspaceId: string): Promise<void> {
  return request("DELETE", workspacePath(workspaceId));
}

export function addSource(workspaceId: string, draft: SourceDraft): Promise<Source> {
  return request("POST", `${workspacePath(workspaceId)}/sources`, {
    path: draft.path,
    // Left blank, the service names the source after its folder.
    name: "",
    services: draft.services.map((service) => toService(draft.path, service)),
  });
}

/** Replaces the services of a saved source. */
export function updateServices(
  workspaceId: string,
  source: Source,
  services: EditedService[],
): Promise<Source> {
  // Only the saved fields: branches are computed by the service.
  return request("PUT", sourcePath(workspaceId, source.id), {
    id: source.id,
    name: source.name,
    path: source.path,
    services: services.map((service) => toService(source.path, service, service.saved)),
  });
}

export function removeSource(workspaceId: string, sourceId: string): Promise<void> {
  return request("DELETE", sourcePath(workspaceId, sourceId));
}

export async function scan(path: string): Promise<ServiceDraft[]> {
  const services = await request<Omit<Service, "id" | "branch">[]>("POST", "/api/scan", { path });
  return services.map((service) => ({
    name: service.name,
    cwd: relativeCwd(path, service.cwd),
    run: service.run ?? "",
    build: service.build ?? "",
    env: toEntries(service.env),
  }));
}

export function findRepos(path: string): Promise<string[]> {
  return request("POST", "/api/find-repos", { path });
}

/** Without a path, lists the home folder. */
export function listDirs(path?: string): Promise<DirListing> {
  const query = path ? `?path=${encodeURIComponent(path)}` : "";
  return request("GET", `/api/fs/dirs${query}`);
}

/** Accepted actions report their progress and later failures on the event stream. */
export function runServiceAction(
  serviceId: string,
  action: ServiceAction,
): Promise<ServiceRuntime> {
  return request("POST", `/api/services/${encodeURIComponent(serviceId)}/${actionPaths[action]}`);
}

export function getInfo(): Promise<ServiceInfo> {
  return request("GET", "/api/info");
}

export function getGitStatuses(workspaceId: string): Promise<GitStatuses> {
  return request("GET", `${workspacePath(workspaceId)}/git`);
}

/** Source and service repositories have the same routes under different parents. */
function gitPath(workspaceId: string, target: GitTarget): string {
  const parent =
    target.kind === "source"
      ? sourcePath(workspaceId, target.id)
      : `/api/services/${encodeURIComponent(target.id)}`;
  return `${parent}/git`;
}

export async function listBranches(workspaceId: string, target: GitTarget): Promise<GitBranch[]> {
  const { branches } = await request<{ branches: GitBranch[] }>(
    "GET",
    `${gitPath(workspaceId, target)}/branches`,
  );
  return branches;
}

export type GitAction = "fetch" | "pull";

/** Fetch and pull take no body; both answer with the new status. */
export function runGitAction(
  workspaceId: string,
  target: GitTarget,
  action: GitAction,
): Promise<GitStatus> {
  return request("POST", `${gitPath(workspaceId, target)}/${action}`);
}

export function checkoutBranch(
  workspaceId: string,
  target: GitTarget,
  branch: string,
): Promise<GitStatus> {
  return request("POST", `${gitPath(workspaceId, target)}/checkout`, { branch });
}

/** Of the repositories of all sources and of the watched ones. */
export function listWorktrees(): Promise<WorktreeListing> {
  return request("GET", "/api/worktrees");
}

/** `git worktree remove`; `path` is one of the listed worktrees. */
export function removeWorktree(path: string): Promise<void> {
  return request("POST", "/api/worktrees/remove", { path });
}

/** The folders watched besides the sources. */
export async function listWatchedRepos(): Promise<string[]> {
  const { repos } = await request<{ repos: string[] }>("GET", "/api/worktrees/repos");
  return repos;
}

/** Replaces the whole watch list and returns it as saved. */
export async function saveWatchedRepos(repos: string[]): Promise<string[]> {
  const saved = await request<{ repos: string[] }>("PUT", "/api/worktrees/repos", { repos });
  return saved.repos;
}

export function stopWorkspace(workspaceId: string): Promise<StopResult> {
  return request("POST", `${workspacePath(workspaceId)}/stop`);
}

/** Oldest first, which is the order of the queue. */
export function listJobs(workspaceId: string): Promise<Job[]> {
  return request("GET", `/api/jobs?workspaceId=${encodeURIComponent(workspaceId)}`);
}

export function actOnJob(jobId: string, action: "approve" | "cancel"): Promise<Job> {
  return request("POST", `/api/jobs/${encodeURIComponent(jobId)}/${action}`);
}

export function rejectJob(jobId: string, reason: string): Promise<Job> {
  return request("POST", `/api/jobs/${encodeURIComponent(jobId)}/reject`, { reason });
}

export function setNeedsApproval(workspaceId: string, needsApproval: boolean): Promise<Workspace> {
  return request("PUT", `${workspacePath(workspaceId)}/approval`, { needsApproval });
}

/** Newest first. */
export function listNotifications(): Promise<ProcessNotification[]> {
  return request("GET", "/api/notifications");
}

export function markNotificationsRead(which: { ids: string[] } | { all: true }): Promise<void> {
  return request("POST", "/api/notifications/read", which);
}

export function listTaskSources(): Promise<TaskSource[]> {
  return request("GET", "/api/tasks/sources");
}

/** `unseenOnly`: only the items not yet seen. */
export function listTaskItems(source: TaskSourceName, unseenOnly = false): Promise<ListedTaskItem[]> {
  const seen = unseenOnly ? "&seen=false" : "";
  return request("GET", `/api/tasks/items?source=${source}${seen}`);
}

/** Hidden issues only with `includeHidden`. */
export function listRedmineIssues(includeHidden: boolean): Promise<RedmineIssue[]> {
  const query = includeHidden ? "?includeHidden=true" : "";
  return request("GET", `/api/tasks/redmine/issues${query}`);
}

/** Also marks everything of the card seen. `url` is of the merge request or issue. */
export function hideTaskCard(source: TaskSourceName, url: string): Promise<void> {
  return request("POST", "/api/tasks/cards/hide", { source, url });
}

export function unhideTaskCard(source: TaskSourceName, url: string): Promise<void> {
  return request("POST", "/api/tasks/cards/unhide", { source, url });
}

/** Read from Redmine every time. */
export function getRedmineIssue(issueId: number): Promise<RedmineIssueDetails> {
  return request("GET", `/api/tasks/redmine/issues/${issueId}`);
}

/** A number gives that issue and its children, other text searches subjects. Not saved. */
export function searchRedmine(query: string): Promise<RedmineIssueInfo[]> {
  return request("GET", `/api/tasks/redmine/search?q=${encodeURIComponent(query)}`);
}

/** The direct children, read from Redmine every time. */
export function listRedmineChildren(issueId: number): Promise<RedmineIssueInfo[]> {
  return request("GET", `/api/tasks/redmine/issues/${issueId}/children`);
}

/** Marks the notes up to `noteId`, the newest one shown. */
export function markRedmineNotesSeen(issueId: number, noteId: number): Promise<void> {
  return request("POST", `/api/tasks/redmine/issues/${issueId}/notes/seen`, { noteId });
}

export function markTaskItemsSeen(ids: string[]): Promise<void> {
  return request("POST", "/api/tasks/items/seen", { ids });
}

export function markAllTaskItemsSeen(source: TaskSourceName): Promise<void> {
  return request("POST", "/api/tasks/items/seen-all", { source });
}

export type TaskSourceSettings = { enabled: boolean } & (
  | { host: string; roles: MrRoles }
  | { url: string }
);

export function saveTaskSource(
  source: TaskSourceName,
  settings: TaskSourceSettings,
): Promise<TaskSource> {
  return request("PUT", `/api/tasks/sources/${source}`, settings);
}

/** Kept in the macOS Keychain for the saved Redmine address. */
export function saveRedmineToken(token: string): Promise<void> {
  return request("PUT", "/api/tasks/sources/redmine/token", { token });
}

export function removeRedmineToken(): Promise<void> {
  return request("DELETE", "/api/tasks/sources/redmine/token");
}

export function refetchTaskSource(source: TaskSourceName): Promise<{ newItems: number }> {
  return request("POST", `/api/tasks/sources/${source}/refetch`);
}
