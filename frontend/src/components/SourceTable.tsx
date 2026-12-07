import { Fragment, useEffect, useRef, useState, type FocusEvent, type ReactNode } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import { ActionMenu, type MenuEntry } from "@/components/ActionMenu";
import { BranchName } from "@/components/BranchName";
import { GitMarks } from "@/components/GitMarks";
import { PortLinks } from "@/components/PortLinks";
import { ServiceActions } from "@/components/ServiceActions";
import { StatusBadge } from "@/components/StatusBadge";
import { Button } from "@/components/ui/button";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { cn } from "@/lib/utils";
import { formatCpu, formatRam, runningServices, runtimeOf, type Runtimes } from "@/metrics";
import { isActive } from "@/serviceActions";
import { gitKey } from "@/git";
import {
  groupSources,
  hasOwnRepository,
  inRankOrder,
  plural,
  searchServices,
  serviceLabel,
  standsForSource,
  type ServiceRanks,
} from "@/sources";
import type { GitStatus, GitStatuses, Service, ServiceAction, Source } from "@/types";

const COLUMNS = 8;
const indents = ["", "pl-7", "pl-14"];
// Actions and "…" stay at the right edge while the other columns scroll under them. Row colors
// are translucent, so these cells repeat them as opaque ones; their rows are `group/row`.
const pinnedCell =
  "sticky z-1 bg-card bg-clip-padding transition-colors group-hover/row:bg-[color-mix(in_srgb,var(--muted)_50%,var(--card))] group-has-aria-expanded/row:bg-[color-mix(in_srgb,var(--muted)_50%,var(--card))] group-data-[state=selected]/row:bg-muted";
// `right-11` is the width of the "…" column.
const actionsCell = cn(pinnedCell, "right-11 shadow-[inset_1px_0_0_var(--border)]");
/** Room left around a focused control for its focus ring. */
const FOCUS_GAP = 4;

/**
 * Scrolls sideways until a control focused from the keyboard is clear of the box's left edge and
 * of the pinned columns. The browser does not: a control under a sticky cell counts as visible.
 */
function scrollClearOfPinned(event: FocusEvent<HTMLTableElement>) {
  const table = event.currentTarget;
  const box = table.parentElement;
  const control = event.target as Element;
  // Menu content is portalled out of the table but its events still arrive here. A mouse click
  // must not move what is being clicked.
  if (!box || !table.contains(control) || !control.matches(":focus-visible")) return;
  if (control.closest("[data-pinned]")) return;
  // After the browser's own focus scrolling.
  requestAnimationFrame(() => {
    const pinned = table.querySelector("th[data-pinned]");
    if (!pinned) return;
    const { left, right, width } = control.getBoundingClientRect();
    const start = box.getBoundingClientRect().left + FOCUS_GAP;
    const end = pinned.getBoundingClientRect().left - FOCUS_GAP;
    // A control wider than the free space shows its start.
    if (left < start || width > end - start) box.scrollBy({ left: left - start });
    else if (right > end) box.scrollBy({ left: right - end });
  });
}

interface SourceTableProps {
  sources: Source[];
  runtimes: Runtimes;
  selectedId: string | undefined;
  /** A source whose services are shown from the start. */
  openSourceId: string | undefined;
  /** Search text; blank lists everything. */
  query: string;
  onSelect: (serviceId: string) => void;
  onAction: (service: Service, action: ServiceAction) => void;
  sourceMenu: (source: Source) => MenuEntry[];
  serviceMenu: (source: Source, service: Service) => MenuEntry[];
  gitStatuses: GitStatuses;
  /** Keys (see `gitKey`) of the repositories with a Git action running. */
  gitBusy: ReadonlySet<string>;
  /** A source's menu opened: its Git entries may need data. */
  onMenuOpen: (source: Source) => void;
  /** Same for a service with a repository of its own. */
  onServiceMenuOpen: (source: Source, service: Service) => void;
  /** Order of the services inside their sources, fixed until the next load. */
  ranks: ServiceRanks;
}

export function SourceTable({
  sources,
  runtimes,
  selectedId,
  openSourceId,
  query,
  onSelect,
  onAction,
  sourceMenu,
  serviceMenu,
  gitStatuses,
  gitBusy,
  onMenuOpen,
  onServiceMenuOpen,
  ranks,
}: SourceTableProps) {
  // Groups start open, sources with several services start closed.
  const [closedGroups, toggleGroup] = useToggleSet();
  const [openSources, toggleSource] = useToggleSet(openSourceId);
  const tableRef = useRef<HTMLTableElement>(null);
  // A new search starts at the top of the list; the table is the scroll box's only child.
  useEffect(() => {
    tableRef.current?.parentElement?.scrollTo({ top: 0 });
  }, [query]);
  // With a single source there is nothing to group: its services are the rows.
  // A source left without services keeps a row of its own, which has its menu.
  const flat = sources.length === 1 && sources[0].services.length > 0;
  // A search opens whatever holds a match, without touching what the user opened or closed.
  const found = searchServices(sources, query);
  const searching = found !== undefined;
  // The layout (rows, groups, their summaries) still comes from all sources.
  const isListed = (source: Source) => !found || found.has(source.id);
  // A search filters the list but keeps its order.
  const listedServices = (source: Source) =>
    inRankOrder(found ? (found.get(source.id) ?? []) : source.services, ranks);

  function menuCell(name: string, entries: MenuEntry[], onOpen?: () => void) {
    return (
      // Using the menu must not also select or toggle the row.
      <TableCell
        data-pinned
        className={cn(pinnedCell, "right-0 w-11")}
        onClick={(event) => event.stopPropagation()}
      >
        <ActionMenu label={`More actions for ${name}`} entries={entries} onOpen={onOpen} />
      </TableCell>
    );
  }

  // A single source shows its marks once, in the page heading.
  const gitOf = (source: Source): GitInfo | undefined =>
    sources.length === 1
      ? undefined
      : {
          status: gitStatuses.sources[source.id],
          busy: gitBusy.has(gitKey({ kind: "source", id: source.id })),
        };

  /** Present only for a service with a repository of its own. */
  const ownGitOf = (service: Service): GitInfo | undefined =>
    hasOwnRepository(service, gitStatuses)
      ? {
          status: gitStatuses.services[service.id],
          busy: gitBusy.has(gitKey({ kind: "service", id: service.id })),
        }
      : undefined;

  /** `forSource` is set on the row that is all there is of its source. */
  function serviceRow(
    source: Source,
    service: Service,
    title: string,
    level: number,
    forSource = false,
  ) {
    const entries = serviceMenu(source, service);
    if (forSource) entries.push(...sourceMenu(source));
    const git = forSource ? gitOf(source) : undefined;
    const ownGit = ownGitOf(service);
    function onMenuOpened() {
      if (forSource) onMenuOpen(source);
      if (ownGit) onServiceMenuOpen(source, service);
    }
    return (
      <ServiceRow
        key={service.id}
        title={title}
        // A row titled after its source still says which service it is, if the names differ.
        serviceName={title === service.name ? undefined : service.name}
        sourceBranch={forSource ? source.branch : null}
        git={git}
        ownGit={ownGit}
        indent={indents[level]}
        label={serviceLabel(source, service)}
        service={service}
        runtimes={runtimes}
        selected={service.id === selectedId}
        onSelect={onSelect}
        onAction={onAction}
        menuCell={menuCell(
          serviceLabel(source, service),
          entries,
          forSource || ownGit ? onMenuOpened : undefined,
        )}
      />
    );
  }

  function sourceRows(source: Source) {
    if (standsForSource(sources, source)) {
      return serviceRow(source, source.services[0], source.name, 1, true);
    }

    const open = searching || openSources.has(source.id);
    return (
      <Fragment key={source.id}>
        <SourceRow
          source={source}
          runtimes={runtimes}
          open={open}
          git={gitOf(source)}
          onToggle={searching ? undefined : () => toggleSource(source.id)}
          menuCell={menuCell(source.name, sourceMenu(source), () => onMenuOpen(source))}
        />
        {open &&
          listedServices(source).map((service) => serviceRow(source, service, service.name, 2))}
      </Fragment>
    );
  }

  function bodyRows() {
    if (!sources.some(isListed)) {
      return (
        <TableRow>
          <TableCell colSpan={COLUMNS} className="py-6 text-center text-muted-foreground">
            No services match
          </TableCell>
        </TableRow>
      );
    }
    if (flat) {
      return listedServices(sources[0]).map((service) =>
        serviceRow(sources[0], service, service.name, 0),
      );
    }
    return groupSources(sources).map((group) => {
      const listed = group.sources.filter(isListed);
      if (listed.length === 0) return null;
      const open = searching || !closedGroups.has(group.folder);
      const onToggle = searching ? undefined : () => toggleGroup(group.folder);
      return (
        <Fragment key={group.folder}>
          <TableRow className={cn("bg-muted/50", onToggle && "cursor-pointer")} onClick={onToggle}>
            <TableCell colSpan={COLUMNS}>
              <ToggleButton open={open} locked={!onToggle}>
                {group.label}
                <span className="font-normal text-muted-foreground">
                  {plural(group.sources.length, "source")}
                </span>
              </ToggleButton>
            </TableCell>
          </TableRow>
          {open && listed.map(sourceRows)}
        </Fragment>
      );
    });
  }

  return (
    // The scroll box is the table's container: its top padding keeps the sticky header from covering a row scrolled into view.
    <Table
      ref={tableRef}
      containerClassName="@container/services scroll-pt-10"
      aria-label={flat ? "Services" : "Sources"}
      onFocus={scrollClearOfPinned}
    >
      {/* Sticky cells with an inner shadow: a collapsed row border would scroll away. */}
      <TableHeader className="[&_th]:sticky [&_th]:top-0 [&_th]:z-10 [&_th]:bg-card [&_th]:shadow-[inset_0_-1px_0_var(--border)]">
        <TableRow>
          <TableHead>{flat ? "Service" : "Source"}</TableHead>
          <TableHead>Status</TableHead>
          <TableHead>PID</TableHead>
          <TableHead>Ports</TableHead>
          <TableHead className="text-right">CPU</TableHead>
          <TableHead className="text-right">RAM</TableHead>
          {/* Pinned on both axes: above the other header cells, still below the search results. */}
          <TableHead data-pinned className="right-11 z-11! text-right shadow-[inset_1px_0_0_var(--border),inset_0_-1px_0_var(--border)]!">
            Actions
          </TableHead>
          <TableHead data-pinned className="right-0 z-11! w-11">
            <span className="sr-only">More actions</span>
          </TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>{bodyRows()}</TableBody>
    </Table>
  );
}

function useToggleSet(initial?: string) {
  const [values, setValues] = useState(() => new Set(initial ? [initial] : []));
  function toggle(value: string) {
    setValues((current) => {
      const next = new Set(current);
      if (!next.delete(value)) next.add(value);
      return next;
    });
  }
  return [values, toggle] as const;
}

/** The click is handled by the row; the button makes it reachable from the keyboard. */
function ToggleButton({
  open,
  locked,
  children,
}: {
  open: boolean;
  /** Held open by a search. */
  locked: boolean;
  children: ReactNode;
}) {
  const Icon = open ? ChevronDown : ChevronRight;
  return (
    <button
      type="button"
      className={cn("flex items-center gap-2 font-medium", locked && "cursor-default")}
      aria-expanded={open}
      aria-disabled={locked || undefined}
    >
      <Icon className="size-4 text-muted-foreground" />
      {children}
    </button>
  );
}

interface SourceRowProps {
  source: Source;
  runtimes: Runtimes;
  open: boolean;
  git: GitInfo | undefined;
  /** Missing while a search holds the source open. */
  onToggle: (() => void) | undefined;
  menuCell: ReactNode;
}

/** A source's Git status (missing without a repository) and whether an action runs. */
interface GitInfo {
  status: GitStatus | null | undefined;
  busy: boolean;
}

/** Summary of a source with several services; actions are on its service rows. */
function SourceRow({ source, runtimes, open, git, onToggle, menuCell }: SourceRowProps) {
  const running = runningServices(source.services, runtimes).map((service) =>
    runtimeOf(runtimes, service),
  );
  const active = running.length > 0;

  return (
    <TableRow className={cn("group/row", onToggle && "cursor-pointer")} onClick={onToggle}>
      <TableCell className={indents[1]}>
        <ToggleButton open={open} locked={!onToggle}>
          {source.name}
        </ToggleButton>
        <div className="flex items-center gap-2 pl-6 text-xs text-muted-foreground">
          {plural(source.services.length, "service")}
          <BranchName owner="Source" branch={source.branch} />
          {git && <GitMarks status={git.status} busy={git.busy} />}
        </div>
      </TableCell>
      <TableCell className="text-muted-foreground">
        {running.length} / {source.services.length} running
      </TableCell>
      <TableCell className="font-mono">—</TableCell>
      <TableCell className="font-mono">
        <PortLinks ports={running.flatMap((runtime) => runtime.ports)} />
      </TableCell>
      <TableCell className="text-right tabular-nums">
        {active ? formatCpu(running.reduce((sum, runtime) => sum + runtime.cpuPercent, 0)) : "—"}
      </TableCell>
      <TableCell className="text-right tabular-nums">
        {active ? formatRam(running.reduce((sum, runtime) => sum + runtime.ramMb, 0)) : "—"}
      </TableCell>
      <TableCell data-pinned className={actionsCell} />
      {menuCell}
    </TableRow>
  );
}

interface ServiceRowProps {
  title: string;
  serviceName: string | undefined;
  /** Only for a row that stands for its source; the service's own branch comes with it. */
  sourceBranch: string | null;
  /** Only for a row that stands for its source. */
  git: GitInfo | undefined;
  /** Only for a service with a repository of its own. */
  ownGit: GitInfo | undefined;
  indent: string | undefined;
  label: string;
  service: Service;
  runtimes: Runtimes;
  selected: boolean;
  onSelect: (serviceId: string) => void;
  onAction: (service: Service, action: ServiceAction) => void;
  menuCell: ReactNode;
}

function ServiceRow({
  title,
  serviceName,
  sourceBranch,
  git,
  ownGit,
  indent,
  label,
  service,
  runtimes,
  selected,
  onSelect,
  onAction,
  menuCell,
}: ServiceRowProps) {
  const runtime = runtimeOf(runtimes, service);
  const active = isActive(runtime);

  return (
    <TableRow
      className="group/row cursor-pointer"
      data-state={selected ? "selected" : undefined}
      onClick={() => onSelect(service.id)}
    >
      <TableCell className={indent}>
        {/* A real button so the row can also be selected from the keyboard. */}
        <Button
          variant="link"
          className="h-auto px-0"
          aria-pressed={selected}
          // The drawer gives the focus back to this button when it closes.
          data-service-name={service.id}
        >
          {title}
        </Button>
        {(serviceName || sourceBranch || service.branch || git?.busy || git?.status || ownGit) && (
          <div className="flex items-center gap-2 text-xs text-muted-foreground">
            {serviceName && <span className="font-mono">{serviceName}</span>}
            <BranchName owner="Source" branch={sourceBranch} />
            {git && <GitMarks status={git.status} busy={git.busy} />}
            <BranchName owner="Service" branch={service.branch} />
            {ownGit && (
              <GitMarks status={ownGit.status} busy={ownGit.busy} unavailable={!ownGit.status} />
            )}
          </div>
        )}
      </TableCell>
      <TableCell>
        <StatusBadge runtime={runtime} />
      </TableCell>
      <TableCell className="font-mono">{runtime.pid ?? "—"}</TableCell>
      <TableCell className="font-mono">
        <PortLinks ports={runtime.ports} />
      </TableCell>
      <TableCell className="text-right tabular-nums">
        {active ? formatCpu(runtime.cpuPercent) : "—"}
      </TableCell>
      <TableCell className="text-right tabular-nums">
        {active ? formatRam(runtime.ramMb) : "—"}
      </TableCell>
      <TableCell data-pinned className={actionsCell}>
        <ServiceActions
          service={service}
          name={label}
          runtime={runtime}
          onAction={onAction}
        />
      </TableCell>
      {menuCell}
    </TableRow>
  );
}
