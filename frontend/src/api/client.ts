import { OFFLINE_MESSAGE } from "@/appInfo";
import { absoluteCwd, relativeCwd } from "@/sources";
import type {
  EditedService,
  SavedService,
  Service,
  ServiceAction,
  ServiceDraft,
  ServiceRuntime,
  Source,
  SourceDraft,
  Workspace,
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

/** A service that is already saved keeps its id and what the forms do not edit. */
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
  };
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

export function stopWorkspace(workspaceId: string): Promise<StopResult> {
  return request("POST", `${workspacePath(workspaceId)}/stop`);
}
