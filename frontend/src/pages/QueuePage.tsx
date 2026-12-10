import { useEffect, useId, useState } from "react";
import { Loader } from "lucide-react";
import * as api from "@/api/client";
import { EmptyState } from "@/components/EmptyState";
import { FormError } from "@/components/FormError";
import { JobCard } from "@/components/JobCard";
import { PageHeading } from "@/components/PageHeading";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { useRequest } from "@/hooks/useRequest";
import { serviceLabel } from "@/sources";
import type { Job, JobState, Workspace } from "@/types";

const HISTORY_ROWS = 20;

const WAITING: JobState[] = ["awaiting_approval", "queued"];
const UNDER_WAY: JobState[] = ["preparing", "ready", "ending"];

interface QueuePageProps {
  workspaces: Workspace[];
  /** The job to bring into view, e.g. from a notification. */
  jobId?: string;
  /** Changes whenever a job may have. */
  revision: number;
  /** Loads the workspaces again, after their approval switch changed. */
  onWorkspacesChanged: () => Promise<unknown>;
}

export function QueuePage({
  workspaces,
  jobId,
  revision,
  onWorkspacesChanged,
}: QueuePageProps) {
  const [jobs, setJobs] = useState<Job[]>();
  const loading = useRequest();
  const workspaceIds = workspaces.map((workspace) => workspace.id).join();

  const reload = () =>
    void loading.run(
      async () => {
        const lists = await Promise.all(workspaces.map(({ id }) => api.listJobs(id)));
        return lists.flat();
      },
      setJobs,
    );
  useEffect(reload, [revision, workspaceIds]);

  function content() {
    if (!jobs) {
      if (loading.error) return null;
      return <EmptyState icon={Loader} title="Loading" description="Reading the queue…" />;
    }
    return workspaces.map((workspace) => (
      <WorkspaceQueue
        key={workspace.id}
        workspace={workspace}
        jobs={jobs.filter((job) => job.workspaceId === workspace.id)}
        jobId={jobId}
        onActed={reload}
        onWorkspacesChanged={onWorkspacesChanged}
      />
    ));
  }

  return (
    <>
      <PageHeading title="Queue" description="Builds and runs that agents asked for." />
      <FormError message={loading.error} />
      {content()}
    </>
  );
}

interface WorkspaceQueueProps {
  workspace: Workspace;
  /** Oldest first, which is the order of the queue. */
  jobs: Job[];
  jobId: string | undefined;
  onActed: () => void;
  onWorkspacesChanged: () => Promise<unknown>;
}

function WorkspaceQueue({
  workspace,
  jobs,
  jobId,
  onActed,
  onWorkspacesChanged,
}: WorkspaceQueueProps) {
  const saving = useRequest();
  const switchId = useId();
  const serviceNames = new Map(
    workspace.sources.flatMap((source) =>
      source.services.map((service) => [service.id, serviceLabel(source, service)] as const),
    ),
  );
  const underWay = jobs.filter((job) => UNDER_WAY.includes(job.state));
  const waiting = jobs.filter((job) => WAITING.includes(job.state));
  const history = jobs
    .filter((job) => !UNDER_WAY.includes(job.state) && !WAITING.includes(job.state))
    .sort((a, b) => (b.endedAt ?? 0) - (a.endedAt ?? 0))
    .slice(0, HISTORY_ROWS);

  function setApproval(needsApproval: boolean) {
    void saving.run(
      async () => {
        await api.setNeedsApproval(workspace.id, needsApproval);
        await onWorkspacesChanged();
      },
      () => {},
    );
  }

  function section(title: string, listed: Job[], empty: string) {
    return (
      <div className="grid gap-2">
        <h3 className="text-muted-foreground">{title}</h3>
        {listed.length === 0 ? (
          <p className="rounded-lg border border-dashed p-3 text-muted-foreground">{empty}</p>
        ) : (
          <ol className="grid gap-2">
            {listed.map((job) => (
              <JobCard
                key={job.id}
                job={job}
                serviceNames={serviceNames}
                highlighted={job.id === jobId}
                onActed={onActed}
              />
            ))}
          </ol>
        )}
      </div>
    );
  }

  return (
    <section className="grid min-w-0 shrink-0 gap-3 text-sm">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h2 className="min-w-0 text-base font-medium break-words">{workspace.name}</h2>
        <div className="flex items-center gap-2">
          <Switch
            id={switchId}
            checked={workspace.needsApproval}
            disabled={saving.busy}
            onCheckedChange={setApproval}
          />
          <Label htmlFor={switchId}>Needs approval</Label>
        </div>
      </div>
      <FormError message={saving.error} />
      {section("Running", underWay, "No job is running.")}
      {section("Waiting", waiting, "No job is waiting.")}
      {section("History", history, "No finished jobs yet.")}
    </section>
  );
}
