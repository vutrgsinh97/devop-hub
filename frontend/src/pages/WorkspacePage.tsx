import { useState } from "react";
import { FolderPlus, Plus, Square } from "lucide-react";
import { ActionMenu, type MenuEntry } from "@/components/ActionMenu";
import { BranchName } from "@/components/BranchName";
import { EmptyState } from "@/components/EmptyState";
import { ListSearch } from "@/components/ListSearch";
import { LogViewer } from "@/components/LogViewer";
import { PageHeading } from "@/components/PageHeading";
import { SourceTable } from "@/components/SourceTable";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import {
  canStopWorkspace,
  runningServices,
  runtimeOf,
  workspaceServices,
  type Runtimes,
} from "@/metrics";
import type { Focus, ManageRequest } from "@/navigation";
import { canRemove } from "@/serviceActions";
import { groupSources, plural, serviceLabel, servicesOf } from "@/sources";
import type { Service, ServiceAction, ServiceLog, ServiceRuntime, Workspace } from "@/types";

function sourceMenu(
  workspaceId: string,
  sourceId: string,
  onManage: (request: ManageRequest) => void,
): MenuEntry[] {
  return [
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
): MenuEntry[] {
  const removable = canRemove(runtime);
  return [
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
}: WorkspacePageProps) {
  const [serviceId, setServiceId] = useState(
    () =>
      focus?.serviceId ??
      workspace.sources.find((source) => source.id === focus?.sourceId)?.services[0]?.id,
  );
  const [query, setQuery] = useState("");
  const { sources } = workspace;
  const items = servicesOf(workspace);
  // Without a choice, the logs follow the first row of the table.
  const firstShown = groupSources(sources)
    .flatMap((group) => group.sources)
    .flatMap((source) => source.services)[0]?.id;
  const selected =
    items.find((item) => item.service.id === serviceId) ??
    items.find((item) => item.service.id === firstShown);
  const running = runningServices(workspaceServices(workspace), runtimes).length;
  const counts = [
    plural(sources.length, "source"),
    plural(items.length, "service"),
    `${running} running`,
  ];
  // A single source has no row of its own, so its branch is named here.
  const branch = sources.length === 1 ? sources[0].branch : null;

  const workspaceId = workspace.id;
  const menu: MenuEntry[] = [
    {
      label: "Rename workspace",
      onSelect: () => onManage({ kind: "renameWorkspace", workspaceId }),
    },
    {
      label: "Remove workspace",
      removes: true,
      onSelect: () => onManage({ kind: "removeWorkspace", workspaceId }),
    },
  ];
  // For the same reason its menu entries are in the workspace menu.
  if (sources.length === 1) menu.push(...sourceMenu(workspaceId, sources[0].id, onManage));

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
            <BranchName owner="Source" branch={branch} />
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
          <ActionMenu label={`More actions for ${workspace.name}`} entries={menu} />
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
      ) : (
        <>
          {/* Takes the height the logs leave and scrolls inside; below the minimum the page scrolls. */}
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
                sourceMenu={(source) => sourceMenu(workspaceId, source.id, onManage)}
                serviceMenu={(source, service) =>
                  serviceMenu(
                    { workspaceId, sourceId: source.id, serviceId: service.id },
                    runtimeOf(runtimes, service),
                    onManage,
                  )
                }
              />
            </CardContent>
          </Card>
          <LogViewer
            service={selected?.service}
            title={selected && serviceLabel(selected.source, selected.service)}
            log={log}
            onWatch={onWatchLog}
            className="h-72 shrink-0"
          />
        </>
      )}
    </>
  );
}
