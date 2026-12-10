import { useState } from "react";
import { Square } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { canStopWorkspace, runtimeOf, workspaceServices } from "@/metrics";
import type { Runtimes } from "@/metrics";
import type { Workspace } from "@/types";

/** The tickets of the jobs that stopping the workspace can fail: all that hold a service. */
function failedTickets(workspace: Workspace, runtimes: Runtimes): number[] {
  const tickets = new Map<string, number>();
  for (const service of workspaceServices(workspace)) {
    const { status, heldBy } = runtimeOf(runtimes, service);
    // A service that is already stopping is left alone.
    if (heldBy && status.state !== "stopping") tickets.set(heldBy.jobId, heldBy.ticket);
  }
  return [...tickets.values()];
}

interface StopWorkspaceButtonProps {
  workspace: Workspace;
  runtimes: Runtimes;
  onStop: (workspace: Workspace) => void;
}

export function StopWorkspaceButton({ workspace, runtimes, onStop }: StopWorkspaceButtonProps) {
  const tickets = failedTickets(workspace, runtimes);
  const named = tickets.map((ticket) => `#${ticket}`).join(", ");
  // The question goes away if the jobs it named are no longer the ones that would fail.
  const [confirming, setConfirming] = useState<string>();
  const close = () => setConfirming(undefined);

  return (
    <>
      <Button
        variant="destructive"
        disabled={!canStopWorkspace(workspace, runtimes)}
        onClick={() => (named ? setConfirming(named) : onStop(workspace))}
      >
        <Square />
        Stop workspace
      </Button>
      <Dialog open={named !== "" && confirming === named} onOpenChange={(open) => !open && close()}>
        <DialogContent className="sm:max-w-sm">
          <DialogHeader>
            <DialogTitle className="break-all">Stop {workspace.name}?</DialogTitle>
            <DialogDescription>
              This can fail {tickets.length === 1 ? "job" : "jobs"} {named}; the services stay stopped
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="outline" onClick={close}>
              Cancel
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                close();
                onStop(workspace);
              }}
            >
              Stop workspace
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
