import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import * as api from "@/api/client";
import { FormError } from "@/components/FormError";
import { LockableDialog, useDialogLock } from "@/components/LockableDialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useRequest } from "@/hooks/useRequest";
import { cn } from "@/lib/utils";
import { folderName } from "@/sources";
import { timeAgo } from "@/taskTime";
import type { BuildResult, Job, JobState } from "@/types";

const STATES: Record<JobState, string> = {
  awaiting_approval: "Awaiting approval",
  queued: "Queued",
  preparing: "Preparing (copy + install)",
  ready: "Ready",
  ending: "Ending",
  done: "Done",
  failed: "Failed",
  rejected: "Rejected",
  cancelled: "Cancelled",
  timed_out: "Timed out",
};

/** The states from which the API lets a job be cancelled. */
const CANCELLABLE: JobState[] = ["awaiting_approval", "queued", "preparing", "ready"];

function buildResult({ ok, interrupted, signal, code }: BuildResult): string {
  if (ok) return "build succeeded";
  if (interrupted) return "build interrupted";
  return `build failed (${signal ? `signal ${signal}` : `code ${code}`})`;
}

interface JobCardProps {
  job: Job;
  /** Of the saved services of the workspace, by id. */
  serviceNames: Map<string, string>;
  highlighted: boolean;
  /** The job was changed from here. */
  onActed: () => void;
}

export function JobCard({ job, serviceNames, highlighted, onActed }: JobCardProps) {
  const { ticket, state, agent, kind, repos, services, reason, builds, endedAt, createdAt } = job;
  const { restoreErrors, support, warnings } = job;
  const acting = useRequest();
  const [rejecting, setRejecting] = useState(false);
  const card = useRef<HTMLLIElement>(null);

  useEffect(() => {
    if (highlighted) card.current?.scrollIntoView({ block: "nearest" });
  }, [highlighted]);

  const act = (action: "approve" | "cancel") =>
    void acting.run(() => api.actOnJob(job.id, action), onActed);
  // A service may have been removed since; a build still remembers its name.
  const nameOf = (id: string) =>
    serviceNames.get(id) ??
    builds.find((build) => build.serviceId === id)?.name ??
    "removed service";
  const supportResult = ({ serviceId, outcome }: Job["support"][number]["results"][number]) => {
    const rebuilt = builds.some((build) => build.serviceId === serviceId && build.ok);
    const done = outcome === "build_failed" ? "build failed" : outcome;
    return `${nameOf(serviceId)} ${rebuilt ? "rebuilt + " : ""}${done}`;
  };

  return (
    <li
      ref={card}
      aria-current={highlighted || undefined}
      className={cn("grid min-w-0 gap-2 rounded-lg border p-3", highlighted && "ring-2 ring-ring")}
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="font-medium">#{ticket}</span>
          <Badge variant="outline">{kind}</Badge>
          <Badge variant={state === "failed" ? "destructive" : "secondary"}>{STATES[state]}</Badge>
          {state === "ready" && job.expiresAt !== null && <TimeLeft until={job.expiresAt} />}
          <span className="text-muted-foreground break-all">
            {agent && `agent ${agent} · `}
            {endedAt === null ? `requested ${timeAgo(createdAt)}` : `ended ${timeAgo(endedAt)}`}
          </span>
        </div>
        <div className="flex gap-1">
          {state === "awaiting_approval" && (
            <>
              <Button size="sm" disabled={acting.busy} onClick={() => act("approve")}>
                Approve
              </Button>
              <Button
                size="sm"
                variant="destructive"
                disabled={acting.busy}
                onClick={() => setRejecting(true)}
              >
                Reject
              </Button>
            </>
          )}
          {CANCELLABLE.includes(state) && (
            <Button
              size="sm"
              variant="outline"
              disabled={acting.busy}
              onClick={() => act("cancel")}
            >
              Cancel
            </Button>
          )}
        </div>
      </div>
      <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1">
        <dt className="text-muted-foreground">Repos</dt>
        <dd className="flex min-w-0 flex-wrap gap-x-3">
          {repos.map(({ repo, worktree }) => (
            <span key={repo} className="break-all" title={`${repo}\nfrom ${worktree}`}>
              {folderName(repo)}
            </span>
          ))}
        </dd>
        <dt className="text-muted-foreground">Services</dt>
        <dd className="flex min-w-0 flex-wrap gap-x-3">
          {services.map((id) => (
            <span key={id} className="break-all">
              {nameOf(id)}
            </span>
          ))}
        </dd>
        {support.length > 0 && (
          <>
            <dt className="text-muted-foreground">Support</dt>
            <dd className="grid min-w-0 gap-1">
              {support.map(({ repo, pulled, results, refused }) => (
                <span
                  key={repo}
                  className={cn("[overflow-wrap:anywhere]", refused && "text-destructive")}
                  title={repo}
                >
                  {refused
                    ? `refused (${refused})`
                    : [folderName(repo), pulled && "pulled", ...results.map(supportResult)]
                        .filter(Boolean)
                        .join(" · ")}
                </span>
              ))}
            </dd>
          </>
        )}
      </dl>
      {reason && <p className="[overflow-wrap:anywhere] whitespace-pre-line">Reason: {reason}</p>}
      {warnings.length > 0 && (
        <div className="text-destructive [overflow-wrap:anywhere]">
          <p>Warnings:</p>
          <ul className="list-disc pl-5">
            {warnings.map((warning, index) => (
              <li key={index}>{warning}</li>
            ))}
          </ul>
        </div>
      )}
      {builds.length > 0 && (
        <ul className="grid gap-1">
          {builds.map((build) => (
            <li
              key={build.serviceId}
              className={cn("break-all", build.ok ? "text-muted-foreground" : "text-destructive")}
            >
              {nameOf(build.serviceId)}: {buildResult(build)}
            </li>
          ))}
        </ul>
      )}
      {restoreErrors.length > 0 && (
        <div className="text-destructive [overflow-wrap:anywhere]">
          <p>Not restored:</p>
          <ul className="list-disc pl-5">
            {restoreErrors.map((error) => (
              <li key={error}>{error}</li>
            ))}
          </ul>
        </div>
      )}
      <FormError message={acting.error} />
      <LockableDialog
        open={rejecting && state === "awaiting_approval"}
        onClose={() => setRejecting(false)}
        className="sm:max-w-md"
      >
        <RejectForm
          job={job}
          onCancel={() => setRejecting(false)}
          onDone={() => {
            setRejecting(false);
            onActed();
          }}
        />
      </LockableDialog>
    </li>
  );
}

/** Counts down to `until`, in milliseconds since the epoch. */
function TimeLeft({ until }: { until: number }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);
  const seconds = Math.max(0, Math.ceil((until - now) / 1000));
  return (
    <span className="tabular-nums">
      {Math.floor(seconds / 60)}:{String(seconds % 60).padStart(2, "0")} left
    </span>
  );
}

interface RejectFormProps {
  job: Job;
  onCancel: () => void;
  onDone: () => void;
}

/** The content of the dialog that asks why a job is rejected. */
function RejectForm({ job, onCancel, onDone }: RejectFormProps) {
  const [reason, setReason] = useState("");
  const request = useRequest();
  const reasonId = useId();
  useDialogLock(request.busy);

  function submit(event: FormEvent) {
    event.preventDefault();
    void request.run(() => api.rejectJob(job.id, reason.trim()), onDone);
  }

  return (
    <form className="grid gap-4" onSubmit={submit}>
      <DialogHeader>
        <DialogTitle>Reject job #{job.ticket}?</DialogTitle>
        <DialogDescription>The reason is passed on with the rejected job.</DialogDescription>
      </DialogHeader>
      <div className="grid gap-2">
        <Label htmlFor={reasonId}>Reason</Label>
        <Input id={reasonId} value={reason} onChange={(event) => setReason(event.target.value)} />
      </div>
      <FormError message={request.error} />
      <DialogFooter>
        <Button type="button" variant="outline" disabled={request.busy} onClick={onCancel}>
          Cancel
        </Button>
        <Button type="submit" variant="destructive" disabled={request.busy || !reason.trim()}>
          Reject
        </Button>
      </DialogFooter>
    </form>
  );
}
