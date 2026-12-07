import type { GitStatuses, Service, Source, Workspace } from "./types";

export function normalizePath(path: string): string {
  return path.trim().replace(/\/+$/, "");
}

export function folderName(path: string): string {
  return path.split("/").filter(Boolean).pop() ?? "/";
}

/** "." for the source folder itself; a path outside it is kept absolute. */
export function relativeCwd(sourcePath: string, cwd: string): string {
  const root = normalizePath(sourcePath);
  const folder = normalizePath(cwd);
  if (folder === root) return ".";
  return folder.startsWith(`${root}/`) ? folder.slice(root.length + 1) : cwd;
}

export function absoluteCwd(sourcePath: string, cwd: string): string {
  const folder = cwd.trim();
  if (folder.startsWith("/")) return folder;
  const relative = folder.replace(/^(\.(\/+|$))+/, "");
  return relative ? `${normalizePath(sourcePath)}/${relative}` : sourcePath;
}

function parentFolder(path: string): string {
  return path.slice(0, path.lastIndexOf("/")) || "/";
}

function commonFolder(folders: string[]): string {
  const [first = [], ...rest] = folders.map((folder) => folder.split("/").filter(Boolean));
  let length = first.length;
  for (const parts of rest) {
    let shared = 0;
    while (shared < length && parts[shared] === first[shared]) shared += 1;
    length = shared;
  }
  return `/${first.slice(0, length).join("/")}`;
}

export interface SourceGroup {
  /** Absolute path of the folder holding the sources. */
  folder: string;
  /** Relative to the common parent; the common parent itself is shown by its own name. */
  label: string;
  sources: Source[];
}

export function groupSources(sources: Source[]): SourceGroup[] {
  const root = commonFolder(sources.map((source) => parentFolder(source.path)));
  const groups = new Map<string, SourceGroup>();
  for (const source of sources) {
    const folder = parentFolder(source.path);
    const group = groups.get(folder) ?? {
      folder,
      label: folder === root ? folderName(root) : folder.slice(root === "/" ? 1 : root.length + 1),
      sources: [],
    };
    group.sources.push(source);
    groups.set(folder, group);
  }
  return [...groups.values()].sort((a, b) => a.label.localeCompare(b.label));
}

/** Position of each service among its source's services, by service id. */
export type ServiceRanks = ReadonlyMap<string, number>;

interface RankInputs {
  /** Whether the service's own repository has changes; false without one. */
  hasChanges: (service: Service) => boolean;
  /** When the service was last started, if ever. */
  lastRunAt: (service: Service) => number | undefined;
}

/**
 * Default order inside each source: services with changes first, then the most recently run,
 * then the never-run ones by name. Computed once per load so rows do not jump around.
 */
export function rankServices(sources: Source[], { hasChanges, lastRunAt }: RankInputs): ServiceRanks {
  const ranks = new Map<string, number>();
  for (const source of sources) {
    const keyed = source.services.map((service) => ({
      service,
      changes: hasChanges(service),
      ran: lastRunAt(service),
    }));
    keyed.sort(
      (a, b) =>
        Number(b.changes) - Number(a.changes) ||
        (b.ran ?? -1) - (a.ran ?? -1) ||
        a.service.name.localeCompare(b.service.name),
    );
    keyed.forEach(({ service }, index) => ranks.set(service.id, index));
  }
  return ranks;
}

/** A copy of the services in rank order; a service without a rank goes last. */
export function inRankOrder(services: Service[], ranks: ServiceRanks): Service[] {
  const rank = (service: Service) => ranks.get(service.id) ?? Number.MAX_SAFE_INTEGER;
  return [...services].sort((a, b) => rank(a) - rank(b));
}

export function servicesOf(workspace: Workspace): { source: Source; service: Service }[] {
  return workspace.sources.flatMap((source) =>
    source.services.map((service) => ({ source, service })),
  );
}

/**
 * The services a search lists, by source id; a source without a match is left out.
 * A match on the source itself lists all its services. Undefined for a blank query.
 */
export function searchServices(
  sources: Source[],
  query: string,
): Map<string, Service[]> | undefined {
  const needle = query.trim().toLowerCase();
  if (!needle) return undefined;
  const matches = (...texts: (string | null)[]) =>
    texts.some((text) => text?.toLowerCase().includes(needle));
  const found = new Map<string, Service[]>();
  for (const source of sources) {
    const whole = matches(source.name, source.branch);
    const services = whole
      ? source.services
      : source.services.filter((service) => matches(service.name, service.branch));
    if (whole || services.length > 0) found.set(source.id, services);
  }
  return found;
}

/** A listed service has a repository of its own, also when its status could not be read. */
export function hasOwnRepository(service: Service, statuses: GitStatuses): boolean {
  return service.id in statuses.services;
}

/**
 * The only service of a source is all there is of it, so it carries the source's actions.
 * Not with a single source: the page heading has them then.
 */
export function standsForSource(sources: Source[], source: Source): boolean {
  return sources.length > 1 && source.services.length === 1;
}

/** A service named after its source needs no second name. */
export function serviceLabel(source: Source, service: Service): string {
  return service.name === source.name ? source.name : `${source.name} / ${service.name}`;
}

/** A folder can be a source in one workspace only. */
export function findSourceOwner(workspaces: Workspace[], path: string): Workspace | undefined {
  const wanted = normalizePath(path);
  return workspaces.find((workspace) => workspace.sources.some((source) => source.path === wanted));
}

export function alreadyAddedMessage(owner: Workspace): string {
  return `This folder is already a source in workspace “${owner.name}”.`;
}

export function plural(count: number, noun: string): string {
  return `${count} ${noun}${count === 1 ? "" : "s"}`;
}
