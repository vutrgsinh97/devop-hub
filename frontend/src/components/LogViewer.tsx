import { useEffect, useId, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Card, CardAction, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { cn } from "@/lib/utils";
import type { Service, ServiceLog } from "@/types";

interface LogViewerProps {
  service: Service | undefined;
  title?: string;
  /** The followed log; it can still be the one of the previous selection. */
  log: ServiceLog | undefined;
  /** Asks the event stream to follow this service. */
  onWatch: (serviceId: string | undefined) => void;
  className?: string;
}

export function LogViewer({ service, title, log, onWatch, className }: LogViewerProps) {
  const followId = useId();
  const [follow, setFollow] = useState(true);
  // "Clear view" only hides lines already shown; the log itself is kept.
  const [clearedUpTo, setClearedUpTo] = useState<Record<string, number>>({});
  const outputRef = useRef<HTMLDivElement>(null);

  const serviceId = service?.id;
  useEffect(() => {
    onWatch(serviceId);
    return () => onWatch(undefined);
  }, [serviceId, onWatch]);

  const lines = log && log.serviceId === serviceId ? log.lines : [];
  const hiddenUpTo = serviceId ? (clearedUpTo[serviceId] ?? 0) : 0;
  const visible = lines.filter((line) => line.id > hiddenUpTo);
  const lastId = visible.at(-1)?.id;

  useEffect(() => {
    const output = outputRef.current;
    if (follow && output) output.scrollTop = output.scrollHeight;
  }, [follow, serviceId, lastId]);

  function clearView() {
    if (!serviceId || lastId === undefined) return;
    setClearedUpTo((current) => ({ ...current, [serviceId]: lastId }));
  }

  return (
    <Card size="sm" className={cn("min-h-0", className)}>
      <CardHeader>
        <CardTitle>Logs{title ? ` — ${title}` : ""}</CardTitle>
        <CardAction className="flex items-center gap-3">
          <div className="flex items-center gap-2">
            <Switch id={followId} checked={follow} onCheckedChange={setFollow} />
            <Label htmlFor={followId}>Follow</Label>
          </div>
          <Button size="sm" variant="outline" disabled={visible.length === 0} onClick={clearView}>
            Clear view
          </Button>
        </CardAction>
      </CardHeader>
      <CardContent className="flex min-h-0 flex-1 flex-col">
        <div
          ref={outputRef}
          tabIndex={0}
          role="log"
          aria-label="Log output"
          className="min-h-0 flex-1 overflow-auto rounded-lg border bg-log-bg p-3 font-mono text-xs leading-5 text-log-foreground"
        >
          {visible.length === 0 ? (
            <p className="text-muted-foreground">No log lines. New output will appear here.</p>
          ) : (
            visible.map((line) => (
              <div key={line.id} className="break-all whitespace-pre-wrap">
                {line.text}
              </div>
            ))
          )}
        </div>
      </CardContent>
    </Card>
  );
}
