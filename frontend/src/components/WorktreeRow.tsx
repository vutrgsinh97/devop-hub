import { ConfirmRemove } from "@/components/ManageDialog";
import { GitMarks } from "@/components/GitMarks";
import { PortLinks } from "@/components/PortLinks";
import { StatusBadge } from "@/components/StatusBadge";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { folderName } from "@/sources";
import { timeAgo } from "@/taskTime";
import type { GoneWorktree, Worktree } from "@/types";

/** The folder name; in `_wt-<ticket>/<repo>` with the folder around it, which tells them apart. */
function worktreeName(path: string): string {
  const [parent = "", name] = path.split("/").filter(Boolean).slice(-2);
  return name && parent.startsWith("_wt-") ? `${parent}/${name}` : folderName(path);
}

interface WorktreeRowProps {
  worktree: Worktree;
  /** The main worktree of its repository, to show where rows of several repos are mixed. */
  repo?: string;
  /** The address of the connected Redmine server, if one is. */
  server: string | undefined;
  onRemove: () => void;
}

export function WorktreeRow({ worktree, repo, server, onRemove }: WorktreeRowProps) {
  const { path, status, services, removeBlocked, isMain, lastCommitAt, agent, createdAt } =
    worktree;
  const name = worktreeName(path);

  return (
    <li className="grid min-w-0 gap-2 rounded-lg border p-3">
      <div className="flex items-start justify-between gap-3">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="font-medium break-all" title={path}>
            {name}
          </span>
          {repo !== undefined && <RepoName repo={repo} />}
          <OriginBadge worktree={worktree} server={server} />
          {worktree.locked && <Badge variant="outline">locked</Badge>}
          {worktree.prunable && <Badge variant="destructive">folder missing</Badge>}
        </div>
        <Button
          variant="destructive"
          size="sm"
          aria-label={`Remove worktree ${name}`}
          disabled={removeBlocked !== null}
          onClick={onRemove}
        >
          Remove
        </Button>
      </div>
      <div className="flex min-w-0 flex-wrap items-center gap-2 text-muted-foreground">
        <span className="font-mono break-all">
          {worktree.branch ?? (worktree.detached ? `detached ${worktree.head}` : "bare")}
        </span>
        <GitMarks status={status} busy={false} />
        {status ? status.changes === 0 && <span>no changes</span> : <span>status unknown</span>}
        {lastCommitAt !== null && <Ago label="last commit" time={lastCommitAt * 1000} />}
      </div>
      {createdAt !== null && <Created agent={agent} time={createdAt * 1000} />}
      {services.length > 0 && (
        <ul className="grid gap-1">
          {services.map((service) => (
            <li key={service.id} className="flex min-w-0 flex-wrap items-center gap-2">
              <span className="break-all">{service.name}</span>
              <StatusBadge runtime={service} />
              <PortLinks ports={service.ports} />
            </li>
          ))}
        </ul>
      )}
      {services.length > 0 && !isMain && (
        <p className="text-muted-foreground">
          Hub service entries point inside this folder. They stay after a removal.
        </p>
      )}
      {removeBlocked && (
        <p className="text-muted-foreground [overflow-wrap:anywhere]">
          Cannot remove: {removeBlocked}
        </p>
      )}
    </li>
  );
}

const ORIGINS = {
  main: "main worktree",
  hub: "Hub",
  claude: "Claude app",
  agent: "Agent",
  other: "Other",
};

function OriginBadge({ worktree, server }: { worktree: Worktree; server: string | undefined }) {
  const { origin, ticket } = worktree;
  return (
    <Badge variant={origin === "main" ? "secondary" : "outline"}>
      {ORIGINS[origin]}
      {ticket !== null && (
        <>
          {" ·"}
          <TicketNumber ticket={ticket} server={server} />
        </>
      )}
    </Badge>
  );
}

/** A link to the issue when a Redmine server is connected. */
export function TicketNumber({ ticket, server }: { ticket: number; server: string | undefined }) {
  if (!server) return <span>#{ticket}</span>;
  return (
    <a
      className="underline underline-offset-4"
      href={`${server}/issues/${ticket}`}
      target="_blank"
      rel="noreferrer"
    >
      #{ticket}
    </a>
  );
}

function RepoName({ repo }: { repo: string }) {
  return (
    <span className="break-all text-muted-foreground" title={repo}>
      in {folderName(repo)}
    </span>
  );
}

/** Who asked the hub for the worktree and when; `time` is in milliseconds. */
function Created({ agent, time }: { agent: string | null; time: number }) {
  return (
    <div className="flex min-w-0 flex-wrap items-center gap-2 text-muted-foreground">
      {agent && <span className="break-all">agent {agent}</span>}
      <Ago label="created" time={time} />
    </div>
  );
}

/** `time` is in milliseconds. */
function Ago({ label, time }: { label: string; time: number }) {
  const date = new Date(time);
  return (
    <time dateTime={date.toISOString()} title={date.toLocaleString()}>
      {label} {timeAgo(time)}
    </time>
  );
}

interface GoneRowProps {
  record: GoneWorktree;
  /** Like the one of `WorktreeRow`. */
  repo?: string;
  server: string | undefined;
}

export function GoneRow({ record, repo, server }: GoneRowProps) {
  return (
    <li className="grid min-w-0 gap-2 rounded-lg border border-dashed p-3">
      <div className="flex min-w-0 flex-wrap items-center gap-2">
        <span className="font-medium break-all" title={record.path}>
          {worktreeName(record.path)}
        </span>
        {repo !== undefined && <RepoName repo={repo} />}
        <Badge variant="outline">
          Hub ·
          <TicketNumber ticket={record.ticket} server={server} />
        </Badge>
        <Badge variant="destructive">gone</Badge>
      </div>
      <Created agent={record.agent} time={record.createdAt * 1000} />
      <p className="text-muted-foreground [overflow-wrap:anywhere]">
        The worktree at {record.path} is no longer there.
      </p>
    </li>
  );
}

interface RemoveWorktreeProps {
  worktree: Worktree;
  onRemove: () => Promise<void>;
  onCancel: () => void;
  onDone: () => void;
}

/** The content of the dialog that asks before a removal. */
export function RemoveWorktree({ worktree, onRemove, onCancel, onDone }: RemoveWorktreeProps) {
  const entries = worktree.services.map((service) => service.name).join(", ");

  return (
    <>
      <DialogHeader>
        <DialogTitle className="break-all">
          Remove worktree “{worktreeName(worktree.path)}”?
        </DialogTitle>
        <DialogDescription className="break-words">
          The folder <span className="break-all">{worktree.path}</span> is deleted from disk. Ignored
          files in it (for example a copied .env) are deleted for good, not moved to the Trash.
          {entries && ` The hub entries pointing inside it stay: ${entries}.`}
        </DialogDescription>
      </DialogHeader>
      <ConfirmRemove
        label="Remove worktree"
        onCancel={onCancel}
        onConfirm={onRemove}
        onDone={onDone}
      />
    </>
  );
}
