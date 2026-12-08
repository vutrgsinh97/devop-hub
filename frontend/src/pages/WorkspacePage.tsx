import { useEffect, useMemo, useRef, useState } from "react";
import { FolderPlus, Loader, Plus, Square } from "lucide-react";
import { ActionMenu, type MenuEntry } from "@/components/ActionMenu";
import { BranchName } from "@/components/BranchName";
import { CheckoutDialog } from "@/components/CheckoutDialog";
import { EmptyState } from "@/components/EmptyState";
import { GitMarks } from "@/components/GitMarks";
import { ListSearch } from "@/components/ListSearch";
import { PageHeading } from "@/components/PageHeading";
import { ServiceDrawer, type DrawerService } from "@/components/ServiceDrawer";
import { SourceTable } from "@/components/SourceTable";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { gitKey, gitMenu } from "@/git";
import { useGit } from "@/hooks/useGit";
import {
  canStopWorkspace,
  runningServices,
  runtimeOf,
  workspaceServices,
  type Runtimes,
} from "@/metrics";
import type { Focus, ManageRequest } from "@/navigation";
import { canRemove } from "@/serviceActions";
import {
  hasOwnRepository,
  plural,
  rankServices,
  serviceLabel,
  servicesOf,
  standsForSource,
} from "@/sources";
import type {
  GitStatus,
  GitTarget,
  Service,
  ServiceAction,
  ServiceLog,
  ServiceRuntime,
  Source,
  Workspace,
} from "@/types";

/** Heads each Git group with its distinct label ("Git (source)") when it is shown alone. */
function withDistinctHeading(entries: MenuEntry[]): MenuEntry[] {
  return entries.map((entry) =>
    entry.group ? { ...entry, group: { ...entry.group, label: entry.group.distinctLabel } } : entry,
  );
}

function sourceMenu(
  workspaceId: string,
  sourceId: string,
  onManage: (request: ManageRequest) => void,
  gitEntries: MenuEntry[],
): MenuEntry[] {
  return [
    ...gitEntries,
    {
      label: "Source settings",
      onSelect: () => onManage({ kind: "sourceSettings", workspaceId, sourceId }),
    },
    {
      label: "Remove source",
      removes: true,
      onSelect: () => onManage({ kind: "removeSource", workspaceId, sourceId }),
    },
  ];
}

function serviceMenu(
  target: { workspaceId: string; sourceId: string; serviceId: string },
  runtime: ServiceRuntime,
  onManage: (request: ManageRequest) => void,
  gitEntries: MenuEntry[],
): MenuEntry[] {
  const removable = canRemove(runtime);
  return [
    ...gitEntries,
    { label: "Edit service", onSelect: () => onManage({ kind: "editService", ...target }) },
    {
      label: removable ? "Remove service" : "Remove service (stop it first)",
      removes: true,
      disabled: !removable,
      onSelect: () => onManage({ kind: "removeService", ...target }),
    },
  ];
}

interface WorkspacePageProps {
  workspace: Workspace;
  focus: Focus | undefined;
  runtimes: Runtimes;
  log: ServiceLog | undefined;
  onWatchLog: (serviceId: string | undefined) => void;
  onAction: (service: Service, action: ServiceAction) => void;
  onStopWorkspace: (workspace: Workspace) => void;
  onAddSource: () => void;
  onManage: (request: ManageRequest) => void;
  /** A Git action changed a repository: the workspace has to be loaded again. */
  onGitChanged: () => void;
  onGitFailed: (doing: string, error: unknown) => void;
}

export function WorkspacePage({
  workspace,
  focus,
  runtimes,
  log,
  onWatchLog,
  onAction,
  onStopWorkspace,
  onAddSource,
  onManage,
  onGitChanged,
  onGitFailed,
}: WorkspacePageProps) {
  /** The service in the drawer; the drawer is closed without one. */
  const [serviceId, setServiceId] = useState(focus?.serviceId);
  const [query, setQuery] = useState("");
  const [checkingOut, setCheckingOut] = useState<GitTarget>();
  const { sources } = workspace;
  const git = useGit({
    workspaceId: workspace.id,
    sources,
    onChanged: onGitChanged,
    onFailed: onGitFailed,
  });
  // The order is worked out when the workspace or the Git status loads; status events and Run
  // clicks change `runtimes` only, so they do not move rows.
  const latestRuntimes = useRef(runtimes);
  latestRuntimes.current = runtimes;
  const ranks = useMemo(
    () =>
      rankServices(sources, {
        hasChanges: (service) => (git.statuses.services[service.id]?.changes ?? 0) > 0,
        lastRunAt: (service) => latestRuntimes.current[service.id]?.lastRunAt,
      }),
    [sources, git.statuses],
  );
  const items = servicesOf(workspace);
  const selected = items.find((item) => item.service.id === serviceId);
  const running = runningServices(workspaceServices(workspace), runtimes).length;
  const counts = [
    plural(sources.length, "source"),
    plural(items.length, "service"),
    `${running} running`,
  ];
  // A single source has no row of its own, so its branch is named here.
  const branch = sources.length === 1 ? sources[0].branch : null;

  const workspaceId = workspace.id;
  /** Branches are loaded when a menu opens, so the "uat" entry is known by then. */
  const loadBranches = (target: GitTarget) => git.loadBranches(target).catch(() => {});
  const sourceTarget = (source: Source): GitTarget => ({
    kind: "source",
    id: source.id,
    name: source.name,
  });
  const loadSourceBranches = (source: Source) => {
    // Without a Git status the source has no repository to list: asking gets a 404.
    if (git.statuses.sources[source.id]) void loadBranches(sourceTarget(source));
  };
  // The heading menu of a single source can be opened before the Git status arrives, so its
  // branches are loaded on whichever comes last.
  const [headingMenuOpen, setHeadingMenuOpen] = useState(false);
  const headingStatusKnown = sources.length === 1 && Boolean(git.statuses.sources[sources[0].id]);
  useEffect(() => {
    if (headingMenuOpen && headingStatusKnown) loadSourceBranches(sources[0]);
    // Only these two start a load; the rest is recreated on every render.
  }, [headingMenuOpen, headingStatusKnown]);
  const serviceTarget = (source: Source, service: Service): GitTarget => ({
    kind: "service",
    id: service.id,
    name: serviceLabel(source, service),
  });
  const gitEntries = (
    target: GitTarget,
    status: GitStatus | null | undefined,
    statusUnknown = false,
  ) =>
    gitMenu({
      target,
      status,
      statusUnknown,
      busy: git.busy.has(gitKey(target)),
      branches: git.branches[gitKey(target)],
      onFetch: () => void git.runAction(target, "fetch"),
      onPull: () => void git.runAction(target, "pull"),
      onCheckoutDialog: () => setCheckingOut(target),
      onCheckout: (branch) =>
        git
          .checkout(target, branch)
          .catch((error) => onGitFailed(`Checkout failed for ${target.name}`, error)),
    });
  const sourceGitEntries = (source: Source) =>
    gitEntries(sourceTarget(source), git.statuses.sources[source.id]);
  const sourceEntries = (source: Source) =>
    sourceMenu(workspaceId, source.id, onManage, sourceGitEntries(source));
  const menu: MenuEntry[] = [
    {
      label: "Rename workspace",
      onSelect: () => onManage({ kind: "renameWorkspace", workspaceId }),
    },
    {
      label: "Shared env",
      onSelect: () => onManage({ kind: "sharedEnv", workspaceId }),
    },
    {
      label: "Remove workspace",
      removes: true,
      onSelect: () => onManage({ kind: "removeWorkspace", workspaceId }),
    },
  ];
  // For the same reason its menu entries are in the workspace menu.
  if (sources.length === 1) menu.push(...sourceEntries(sources[0]));
  // Listed with null: it has a repository, the status failed.
  const statusFailed = (service: Service) =>
    hasOwnRepository(service, git.statuses) && !git.statuses.services[service.id];
  const serviceGitEntries = (source: Source, service: Service) =>
    gitEntries(
      serviceTarget(source, service),
      git.statuses.services[service.id],
      statusFailed(service),
    );
  const serviceEntries = (source: Source, service: Service, repoEntries: MenuEntry[] = []) =>
    serviceMenu(
      { workspaceId, sourceId: source.id, serviceId: service.id },
      runtimeOf(runtimes, service),
      onManage,
      [...serviceGitEntries(source, service), ...repoEntries],
    );
  const loadServiceBranches = (source: Source, service: Service) =>
    void loadBranches(serviceTarget(source, service));

  function drawerService({ source, service }: { source: Source; service: Service }): DrawerService {
    const listed = hasOwnRepository(service, git.statuses);
    const ownRepo = listed || Boolean(service.branch);
    const target = ownRepo ? serviceTarget(source, service) : sourceTarget(source);
    const forSource = standsForSource(sources, source);
    // As in the table, a row that stands for its source offers all of the source's entries.
    // The drawer also gives a service in the source's repository that repository's Git actions,
    // headed as the source's so the user sees that they reach every service sharing it.
    const entries = forSource
      ? [...serviceEntries(source, service), ...sourceEntries(source)]
      : serviceEntries(
          source,
          service,
          ownRepo ? [] : withDistinctHeading(sourceGitEntries(source)),
        );
    return {
      source,
      service,
      runtime: runtimeOf(runtimes, service),
      git: {
        status: ownRepo ? git.statuses.services[service.id] : git.statuses.sources[source.id],
        busy: git.busy.has(gitKey(target)),
        unavailable: statusFailed(service),
      },
      menu: entries,
      onMenuOpen: () => {
        if (forSource || !ownRepo) loadSourceBranches(source);
        if (listed) loadServiceBranches(source, service);
      },
    };
  }

  return (
    <>
      <PageHeading
        title={workspace.name}
        description={
          // The branch only gets what the counts leave, so it shrinks first.
          <span className="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-1">
            <span className="truncate">
              {counts.join(" · ")}
              {branch && " ·"}
            </span>
            <span className="flex min-w-0 items-center gap-2">
              <BranchName owner="Source" branch={branch} />
              {sources.length === 1 && (
                <GitMarks
                  status={git.statuses.sources[sources[0].id]}
                  busy={git.busy.has(gitKey(sourceTarget(sources[0])))}
                />
              )}
            </span>
          </span>
        }
      >
        <div className="flex gap-2">
          <Button variant="outline" onClick={onAddSource}>
            <Plus />
            Add source
          </Button>
          <Button
            variant="destructive"
            disabled={!canStopWorkspace(workspace, runtimes)}
            onClick={() => onStopWorkspace(workspace)}
          >
            <Square />
            Stop workspace
          </Button>
          <ActionMenu
            label={`More actions for ${workspace.name}`}
            entries={menu}
            onOpen={() => setHeadingMenuOpen(true)}
            onClose={() => setHeadingMenuOpen(false)}
          />
        </div>
      </PageHeading>
      {sources.length === 0 ? (
        <EmptyState
          icon={FolderPlus}
          title="No sources yet"
          description="Add a source folder to see its services and run, stop or build them here."
          actionLabel="Add source"
          onAction={onAddSource}
        />
      ) : !git.loaded ? (
        // Rows are ordered by Git status: showing them before it loads would move them once.
        <EmptyState
          icon={Loader}
          title="Loading"
          description="Reading the Git status of the sources…"
        />
      ) : (
        // Takes the remaining height and scrolls inside; below the minimum the page scrolls.
        <Card className="min-h-56 flex-1">
          <CardContent className="flex min-h-0 flex-1 flex-col gap-3">
            <ListSearch value={query} onChange={setQuery} />
            <SourceTable
              sources={sources}
              runtimes={runtimes}
              selectedId={selected?.service.id}
              openSourceId={focus?.sourceId}
              query={query}
              onSelect={setServiceId}
              onAction={onAction}
              gitStatuses={git.statuses}
              gitBusy={git.busy}
              ranks={ranks}
              onMenuOpen={loadSourceBranches}
              onServiceMenuOpen={loadServiceBranches}
              sourceMenu={sourceEntries}
              serviceMenu={serviceEntries}
            />
          </CardContent>
        </Card>
      )}
      <ServiceDrawer
        // Not before the Git status: the header and menu depend on it.
        item={git.loaded && selected ? drawerService(selected) : undefined}
        log={log}
        onWatchLog={onWatchLog}
        onAction={onAction}
        onClose={() => setServiceId(undefined)}
      />
      <CheckoutDialog
        target={checkingOut}
        busyKeys={git.busy}
        branches={git.branches}
        onLoadBranches={git.loadBranches}
        onCheckout={git.checkout}
        onClose={() => setCheckingOut(undefined)}
      />
    </>
  );
}
