import { Badge } from "@/components/ui/badge";
import { cn } from "@/lib/utils";
import { heldText } from "@/serviceActions";
import type { ServiceRuntime, ServiceStatus } from "@/types";

const styles: Record<ServiceStatus["state"], { label: string; dot: string }> = {
  stopped: { label: "Stopped", dot: "bg-status-idle" },
  starting: { label: "Starting", dot: "animate-pulse bg-warning" },
  running: { label: "Running", dot: "bg-success shadow-running" },
  stopping: { label: "Stopping", dot: "animate-pulse bg-warning" },
  building: { label: "Building", dot: "animate-pulse bg-info" },
  exited: { label: "Exited", dot: "bg-destructive" },
};

function statusText(status: ServiceStatus): string {
  const { label } = styles[status.state];
  if (status.state !== "exited") return label;
  return `${label} (${"signal" in status ? status.signal : status.code})`;
}

/**
 * The process status, with separate marks while the last build did not succeed and while a
 * job holds the service.
 */
export function StatusBadge({
  runtime,
}: {
  runtime: Pick<ServiceRuntime, "status" | "lastBuild" | "heldBy">;
}) {
  const { status, lastBuild, heldBy } = runtime;
  return (
    <div className="flex flex-wrap gap-1">
      <Badge variant="outline">
        <span aria-hidden className={cn("size-1.5 rounded-full", styles[status.state].dot)} />
        {statusText(status)}
      </Badge>
      {heldBy && (
        <Badge variant="secondary" title={heldText(heldBy)}>
          #{heldBy.ticket}
        </Badge>
      )}
      {lastBuild && !lastBuild.ok && (
        <Badge variant="destructive">
          {lastBuild.interrupted ? "Build interrupted" : "Build failed"}
        </Badge>
      )}
    </div>
  );
}
