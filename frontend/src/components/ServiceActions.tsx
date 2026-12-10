import { useState, type ComponentProps, type MouseEvent } from "react";
import {
  ChevronDown,
  Hammer,
  Loader,
  Play,
  RefreshCw,
  RotateCw,
  Square,
  type LucideIcon,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { usePressLock } from "@/hooks/usePressLock";
import { cn } from "@/lib/utils";
import { actionLabels, canRunAction, heldText, isActive } from "@/serviceActions";
import type { Service, ServiceAction, ServiceRuntime } from "@/types";

const icons: Record<ServiceAction, LucideIcon> = {
  run: Play,
  stop: Square,
  restart: RotateCw,
  build: Hammer,
  buildRestart: RefreshCw,
};

/**
 * The two controls of a service: Run and Build, or Stop and Restart once it has a process.
 * One that a job holds always offers Stop.
 */
function controlsOf(runtime: ServiceRuntime) {
  const { state } = runtime.status;
  const active = isActive(runtime) || state === "starting" || state === "stopping";
  const primary: ServiceAction = active || runtime.heldBy ? "stop" : "run";
  // A build leaves the process alone, so a running service that builds shows Build, not Restart.
  const secondary: ServiceAction = active && state !== "building" ? "restart" : "build";
  let busy: ServiceAction | undefined;
  if (state === "stopping") busy = primary;
  if (state === "building") busy = secondary;
  return { primary, secondary, busy };
}

/** Acting on a service must not also select its row. */
const keepFromRow = (event: MouseEvent) => event.stopPropagation();

interface ServiceActionsProps {
  service: Service;
  /** Names the service for screen readers; service names repeat across sources. */
  name: string;
  runtime: ServiceRuntime;
  onAction: (service: Service, action: ServiceAction) => void;
  /** For a list whose rows move: one lock for the Run and Stop of all of them. */
  listLock?: { locked: boolean; lock: () => void };
}

export function ServiceActions({
  service,
  name,
  runtime,
  onAction,
  listLock,
}: ServiceActionsProps) {
  const { primary, secondary, busy } = controlsOf(runtime);
  const can = (action: ServiceAction) => canRunAction(action, service, runtime);
  // Build stays available for a running service, so its menu lists it between the other two.
  const menu: ServiceAction[] =
    secondary === "restart" ? ["restart", "build", "buildRestart"] : ["build", "buildRestart"];
  const optionsLabel = `${actionLabels[secondary]} options`;
  const { heldBy } = runtime;
  /** The tooltip: why a held service cannot do it, or else the action itself. */
  const hint = (action: ServiceAction, label: string) =>
    heldBy && action !== "stop" ? heldText(heldBy) : label;
  // Stopping a held service fails its job, so it is asked first. The question goes away
  // if that job lets go of the service, or the service is already stopping.
  const [confirmingJob, setConfirmingJob] = useState<string>();
  const confirming = heldBy !== undefined && confirmingJob === heldBy.jobId && can("stop");
  // Run and Stop take each other's place: a second click or Enter, or one aimed at the control
  // that was just replaced, must not undo what happened.
  const ownLock = usePressLock(primary);
  const locked = ownLock.locked || Boolean(listLock?.locked);
  const canPress = (action: ServiceAction) => can(action) && !(locked && action === primary);

  function perform(action: ServiceAction) {
    if (action === primary) {
      ownLock.lock();
      listLock?.lock();
    }
    onAction(service, action);
  }

  function actionButton(
    action: ServiceAction,
    variant: ComponentProps<typeof Button>["variant"],
    className?: string,
  ) {
    const Icon = action === busy ? Loader : icons[action];
    const label = actionLabels[action];
    return (
      // The title is on a wrapper: a disabled button gets no pointer events, so no tooltip.
      <span className="flex" title={hint(action, label)}>
        <Button
          size="sm"
          variant={variant}
          className={className}
          aria-label={`${label} ${name}`}
          disabled={!canPress(action)}
          onClick={(event) => {
            keepFromRow(event);
            if (action === "stop" && heldBy) setConfirmingJob(heldBy.jobId);
            else perform(action);
          }}
        >
          <Icon className={cn(action === busy && "animate-spin")} />
          {/* Icon only in a narrow services table, so the pinned columns leave room for the rest. */}
          <span className="@max-3xl/services:hidden">{label}</span>
        </Button>
      </span>
    );
  }

  // A disabled control is neutral: only an action that can run is colored.
  let primaryVariant: ComponentProps<typeof Button>["variant"] = "ghost";
  if (canPress(primary)) primaryVariant = primary === "run" ? "success" : "destructive";
  // Stronger than the variants' own hover, which is hard to see on a hovered row.
  const primaryHover =
    primary === "run"
      ? "hover:bg-success/25 dark:hover:bg-success/35"
      : "hover:bg-destructive/25 dark:hover:bg-destructive/35";

  return (
    <div className="flex justify-end gap-1">
      {actionButton(primary, primaryVariant, canPress(primary) ? primaryHover : undefined)}
      <div className="flex">
        {/* Bordered at rest, so the neutral pair still reads as a button. */}
        {actionButton(secondary, "neutral", "rounded-r-none border-border")}
        {/* Not modal, like the "…" menu: the rest of the page stays usable. */}
        <DropdownMenu modal={false}>
          <span className="flex" title={hint(secondary, optionsLabel)}>
            <DropdownMenuTrigger asChild>
              <Button
                size="icon-sm"
                variant="neutral"
                className="w-5 rounded-l-none border-border border-l-0"
                aria-label={`${optionsLabel} for ${name}`}
                disabled={!menu.some(can)}
                onClick={keepFromRow}
              >
                <ChevronDown />
              </Button>
            </DropdownMenuTrigger>
          </span>
          {/* Portalled, but React still passes its clicks to the row. */}
          <DropdownMenuContent align="end" className="w-auto min-w-40" onClick={keepFromRow}>
            {menu.map((action) => {
              const Icon = icons[action];
              const label = actionLabels[action];
              return (
                <DropdownMenuItem
                  key={action}
                  aria-label={`${label} ${name}`}
                  title={hint(action, label)}
                  disabled={!can(action)}
                  onSelect={() => onAction(service, action)}
                >
                  <Icon />
                  {label}
                </DropdownMenuItem>
              );
            })}
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
      {/* Portalled like the menu, so its clicks must be kept from the row too. */}
      <div className="contents" onClick={keepFromRow}>
        <Dialog open={confirming} onOpenChange={(open) => !open && setConfirmingJob(undefined)}>
          <DialogContent className="sm:max-w-sm">
            <DialogHeader>
              <DialogTitle className="break-all">Stop {name}?</DialogTitle>
              <DialogDescription>
                This fails job #{heldBy?.ticket}; the service stays stopped
              </DialogDescription>
            </DialogHeader>
            <DialogFooter>
              <Button variant="outline" onClick={() => setConfirmingJob(undefined)}>
                Cancel
              </Button>
              <Button
                variant="destructive"
                onClick={() => {
                  setConfirmingJob(undefined);
                  perform("stop");
                }}
              >
                Stop
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      </div>
    </div>
  );
}
