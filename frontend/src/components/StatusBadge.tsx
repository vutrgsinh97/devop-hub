import { Badge } from "@/components/ui/badge";
import { cn } from "@/lib/utils";
import type { ServiceRuntime, ServiceStatus } from "@/types";

const styles: Record<ServiceStatus["state"], { label: string; dot: string }> = {
  stopped: { label: "Stopped", dot: "bg-muted-foreground/50" },
  starting: { label: "Starting", dot: "animate-pulse bg-amber-500" },
  running: { label: "Running", dot: "bg-emerald-500" },
  stopping: { label: "Stopping", dot: "animate-pulse bg-amber-500" },
  building: { label: "Building", dot: "animate-pulse bg-blue-500" },
  exited: { label: "Exited", dot: "bg-orange-500" },
};

function statusText(status: ServiceStatus): string {
  const { label } = styles[status.state];
  if (status.state !== "exited") return label;
  return `${label} (${status.signal ?? status.code})`;
}

/** The process status, with a separate mark while the last build did not succeed. */
export function StatusBadge({ runtime }: { runtime: ServiceRuntime }) {
  const { status, lastBuild } = runtime;
  return (
    <div className="flex flex-wrap gap-1">
      <Badge variant="outline">
        <span aria-hidden className={cn("size-1.5 rounded-full", styles[status.state].dot)} />
        {statusText(status)}
      </Badge>
      {lastBuild && !lastBuild.ok && (
        <Badge variant="destructive">
          {lastBuild.interrupted ? "Build interrupted" : "Build failed"}
        </Badge>
      )}
    </div>
  );
}
