import { useRef, type ReactNode } from "react";
import { ActionMenu, type MenuEntry } from "@/components/ActionMenu";
import { BranchName } from "@/components/BranchName";
import { GitMarks } from "@/components/GitMarks";
import { LogViewer } from "@/components/LogViewer";
import { PortLinks } from "@/components/PortLinks";
import { ServiceActions } from "@/components/ServiceActions";
import { StatusBadge } from "@/components/StatusBadge";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { usePageDrawer } from "@/hooks/usePageDrawer";
import { formatCpu, formatRam } from "@/metrics";
import { isActive } from "@/serviceActions";
import { serviceLabel } from "@/sources";
import type {
  BuildResult,
  GitStatus,
  Service,
  ServiceAction,
  ServiceLog,
  ServiceRuntime,
  Source,
} from "@/types";

/** The service a drawer shows, with what the page knows about it. */
export interface DrawerService {
  source: Source;
  service: Service;
  runtime: ServiceRuntime;
  /** Of the repository the service is in: its own one, else the source's. */
  git: { status: GitStatus | null | undefined; busy: boolean; unavailable: boolean };
  menu: MenuEntry[];
  onMenuOpen: () => void;
}

interface ServiceDrawerProps {
  /** Missing: the drawer is closed. */
  item: DrawerService | undefined;
  log: ServiceLog | undefined;
  onWatchLog: (serviceId: string | undefined) => void;
  onAction: (service: Service, action: ServiceAction) => void;
  onClose: () => void;
}

function buildOutcome(build: BuildResult): string {
  if (build.ok) return "Succeeded";
  if (build.interrupted) return "Interrupted";
  const reason = build.signal ?? build.code;
  return reason === undefined ? "Failed" : `Failed (${reason})`;
}

function buildText(build: BuildResult | undefined): string {
  if (!build) return "—";
  const finished = new Date(build.finishedAt).toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  });
  return `${buildOutcome(build)} · ${finished}`;
}

function Info({ label, wide, children }: { label: string; wide?: boolean; children: ReactNode }) {
  return (
    <div className={wide ? "col-span-full min-w-0" : "min-w-0"}>
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className="break-all">{children}</dd>
    </div>
  );
}

/** Details, actions and log of one service, beside a page that stays usable. */
export function ServiceDrawer({ item, log, onWatchLog, onAction, onClose }: ServiceDrawerProps) {
  // The content stays while the drawer slides out.
  const lastItem = useRef(item);
  if (item) lastItem.current = item;
  const shown = item ?? lastItem.current;
  // A row hidden by a search or a closed group has no button, and the focus is then left to
  // the browser.
  const drawer = usePageDrawer(() => {
    if (!shown) return;
    const selector = `[data-service-name="${CSS.escape(shown.service.id)}"]`;
    document.querySelector<HTMLElement>(selector)?.focus();
  });

  return (
    <Sheet modal={false} open={Boolean(item)} onOpenChange={(open) => !open && onClose()}>
      <SheetContent {...drawer}>
        {shown && (
          <DrawerBody item={shown} log={log} onWatchLog={onWatchLog} onAction={onAction} />
        )}
      </SheetContent>
    </Sheet>
  );
}

function DrawerBody({
  item,
  log,
  onWatchLog,
  onAction,
}: Pick<ServiceDrawerProps, "log" | "onWatchLog" | "onAction"> & { item: DrawerService }) {
  const { source, service, runtime, git, menu, onMenuOpen } = item;
  const label = serviceLabel(source, service);
  const active = isActive(runtime);
  const env = Object.entries(service.env ?? {});

  return (
    <>
      <SheetHeader className="pr-12">
        <SheetTitle className="break-all">{service.name}</SheetTitle>
        <SheetDescription asChild>
          <div className="flex flex-wrap items-center gap-2">
            <span className="break-all">{source.name}</span>
            <BranchName
              owner={service.branch ? "Service" : "Source"}
              branch={service.branch ?? source.branch}
            />
            <GitMarks status={git.status} busy={git.busy} unavailable={git.unavailable} />
            <StatusBadge runtime={runtime} />
          </div>
        </SheetDescription>
      </SheetHeader>
      <div className="@container flex min-h-0 flex-1 flex-col gap-4 overflow-auto px-4 pb-4">
        <dl className="grid shrink-0 grid-cols-2 gap-3 @md:grid-cols-4">
          <Info label="PID">
            <span className="font-mono">{runtime.pid ?? "—"}</span>
          </Info>
          <Info label="Ports">
            <div className="font-mono">
              <PortLinks ports={runtime.ports} />
            </div>
          </Info>
          <Info label="CPU">
            <span className="tabular-nums">{active ? formatCpu(runtime.cpuPercent) : "—"}</span>
          </Info>
          <Info label="RAM">
            <span className="tabular-nums">{active ? formatRam(runtime.ramMb) : "—"}</span>
          </Info>
          <Info label="Working folder" wide>
            <span className="font-mono">{service.cwd}</span>
          </Info>
          <Info label="Run command" wide>
            <span className="font-mono">{service.run || "—"}</span>
          </Info>
          <Info label="Build command" wide>
            <span className="font-mono">{service.build || "—"}</span>
          </Info>
          <Info label="Environment" wide>
            {env.length === 0
              ? "—"
              : env.map(([key, value]) => (
                  <div key={key} className="font-mono">
                    {key} = {value}
                  </div>
                ))}
          </Info>
          <Info label="Last build" wide>
            {buildText(runtime.lastBuild)}
          </Info>
        </dl>
        {/* Keyed: the press lock of one service must not carry over to the next. */}
        <div key={service.id} className="flex shrink-0 items-center gap-1">
          <ServiceActions service={service} name={label} runtime={runtime} onAction={onAction} />
          <ActionMenu label={`More actions for ${label}`} entries={menu} onOpen={onMenuOpen} />
        </div>
        <LogViewer service={service} log={log} onWatch={onWatchLog} className="min-h-72 flex-1" />
      </div>
    </>
  );
}
