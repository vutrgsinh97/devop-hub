import { useEffect, useId, useRef, useState } from "react";
import { FolderGit2, Loader, RefreshCw, X } from "lucide-react";
import * as api from "@/api/client";
import { EmptyState } from "@/components/EmptyState";
import { FolderBrowser } from "@/components/FolderBrowser";
import { FormError } from "@/components/FormError";
import { LockableDialog } from "@/components/LockableDialog";
import { PageHeading } from "@/components/PageHeading";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { GoneRow, RemoveWorktree, TicketNumber, WorktreeRow } from "@/components/WorktreeRow";
import { useRequest } from "@/hooks/useRequest";
import type { Runtimes } from "@/metrics";
import type { GoneWorktree, Worktree, WorktreeListing, WorktreeRepo } from "@/types";

/** The address of the Redmine server that is connected in Tasks, if one is. */
function useRedmineServer(): string | undefined {
  const [server, setServer] = useState<string>();
  useEffect(() => {
    api
      .listTaskSources()
      .then((sources) => {
        const redmine = sources.find((item) => item.source === "redmine");
        if (redmine?.enabled && redmine.tokenSet) setServer(redmine.url);
      })
      // Without it the ticket numbers are just not links.
      .catch(() => {});
  }, []);
  return server;
}

interface Loaded extends WorktreeListing {
  watched: string[];
}

async function load(): Promise<Loaded> {
  const [listing, watched] = await Promise.all([api.listWorktrees(), api.listWatchedRepos()]);
  return { ...listing, watched };
}

type Grouping = "ticket" | "repo";

interface TicketGroup {
  ticket: number | null;
  rows: { repo: string; worktree: Worktree }[];
  gone: GoneWorktree[];
}

/** The newest ticket numbers first, the rows without one last. */
function ticketGroups(repos: WorktreeRepo[], gone: GoneWorktree[]): TicketGroup[] {
  const groups = new Map<number | null, TicketGroup>();
  function group(ticket: number | null): TicketGroup {
    const found = groups.get(ticket) ?? { ticket, rows: [], gone: [] };
    groups.set(ticket, found);
    return found;
  }
  for (const repo of repos) {
    for (const worktree of repo.worktrees) {
      group(worktree.ticket).rows.push({ repo: repo.root, worktree });
    }
  }
  for (const record of gone) group(record.ticket).gone.push(record);
  return [...groups.values()].sort((a, b) => (b.ticket ?? -1) - (a.ticket ?? -1));
}

/** The listing says nothing about jobs, so the holders come from the live runtimes. */
function withHolders(repo: WorktreeRepo, runtimes: Runtimes): WorktreeRepo {
  return {
    ...repo,
    worktrees: repo.worktrees.map((worktree) => ({
      ...worktree,
      services: worktree.services.map((service) => ({
        ...service,
        heldBy: runtimes[service.id]?.heldBy,
      })),
    })),
  };
}

interface WorktreesPageProps {
  runtimes: Runtimes;
  onChanged: () => void;
}

export function WorktreesPage({ runtimes, onChanged }: WorktreesPageProps) {
  const [loaded, setLoaded] = useState<Loaded>();
  const [showAll, setShowAll] = useState(false);
  const [grouping, setGrouping] = useState<Grouping>("ticket");
  const [removing, setRemoving] = useState<Worktree>();
  const loading = useRequest();
  const saving = useRequest();
  const server = useRedmineServer();
  const switchId = useId();

  const reload = () => void loading.run(load, setLoaded);
  useEffect(reload, []);

  function watch(folders: string[]) {
    void saving.run(
      () => api.saveWatchedRepos(folders),
      (watched) => {
        // The next edit builds on this list, also if the reload fails.
        setLoaded((current) => current && { ...current, watched });
        reload();
      },
    );
  }
  const watchLocked = saving.busy || loading.busy;

  // A failed removal can mean that the shown list is out of date.
  const removeFailed = useRef(false);

  async function remove(path: string) {
    removeFailed.current = true;
    await api.removeWorktree(path);
    removeFailed.current = false;
  }

  function closeRemove() {
    setRemoving(undefined);
    if (removeFailed.current) reload();
    removeFailed.current = false;
  }

  const shown = loaded?.repos
    .filter(
      // A repo that could not be listed is kept: its error has to be seen. So is one with a
      // gone worktree.
      (repo) =>
        showAll ||
        repo.error ||
        repo.worktrees.some((worktree) => !worktree.isMain) ||
        loaded.gone.some((record) => record.repo === repo.root),
    )
    .map((repo) => withHolders(repo, runtimes));

  function content() {
    if (!loaded || !shown) {
      if (loading.error) return null;
      return <EmptyState icon={Loader} title="Loading" description="Reading the worktrees…" />;
    }
    if (shown.length === 0 && loaded.gone.length === 0) {
      return (
        <EmptyState
          icon={FolderGit2}
          title="No worktrees found"
          description={
            loaded.repos.length === 0
              ? "Add a source to a workspace or watch a repo to see its worktrees here."
              : "No repository has a worktree besides its main one."
          }
        />
      );
    }
    if (grouping === "ticket") {
      return (
        <>
          {shown
            .filter((repo) => repo.error)
            .map((repo) => (
              <FormError key={repo.root} message={`${repo.root}: ${repo.error}`} />
            ))}
          {ticketGroups(shown, loaded.gone).map((group) => (
            <TicketSection
              key={group.ticket ?? "none"}
              group={group}
              server={server}
              onRemove={setRemoving}
            />
          ))}
        </>
      );
    }
    // A gone worktree may be of a repo that is no longer listed.
    const unlisted = new Set(loaded.gone.map((record) => record.repo));
    for (const repo of shown) unlisted.delete(repo.root);
    const sections: WorktreeRepo[] = [
      ...shown,
      ...[...unlisted].map((root) => ({
        root,
        fromSource: false,
        watched: false,
        error: null,
        worktrees: [],
      })),
    ];
    return sections.map((repo) => (
      <RepoSection
        key={repo.root}
        repo={repo}
        gone={loaded.gone.filter((record) => record.repo === repo.root)}
        server={server}
        onRemove={setRemoving}
      />
    ));
  }

  return (
    <>
      <PageHeading
        title="Worktrees"
        description="Git worktrees made by agents, to watch and clean up."
      >
        <div className="flex flex-wrap items-center gap-3">
          <div role="group" aria-label="Group by" className="flex items-center gap-1">
            <span className="mr-1 text-sm text-muted-foreground">Group by:</span>
            {(["ticket", "repo"] as const).map((value) => (
              <Button
                key={value}
                size="sm"
                variant={grouping === value ? "secondary" : "ghost"}
                aria-pressed={grouping === value}
                onClick={() => setGrouping(value)}
              >
                {value === "ticket" ? "Ticket" : "Repo"}
              </Button>
            ))}
          </div>
          <div className="flex items-center gap-2">
            <Switch id={switchId} checked={showAll} onCheckedChange={setShowAll} />
            <Label htmlFor={switchId}>Show all repos</Label>
          </div>
          <FolderBrowser
            label="Watch a repo…"
            path=""
            // The whole list is saved, so it has to be known first.
            disabled={!loaded || watchLocked}
            onSelect={(folder) => loaded && watch([...loaded.watched, folder])}
            onAddFolders={(folders) => loaded && watch([...loaded.watched, ...folders])}
          />
          <Button variant="outline" disabled={loading.busy} onClick={reload}>
            <RefreshCw className={loading.busy ? "animate-spin" : undefined} />
            Refresh
          </Button>
        </div>
      </PageHeading>
      <FormError message={loading.error} />
      <FormError message={saving.error} />
      {loaded && loaded.watched.length > 0 && (
        <div className="flex min-w-0 flex-wrap items-center gap-2 text-sm">
          <span className="text-muted-foreground">Watched:</span>
          {loaded.watched.map((folder) => (
            <span key={folder} className="flex min-w-0 items-center gap-1 rounded-lg border pl-2">
              <span className="font-mono text-xs break-all">{folder}</span>
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label={`Stop watching ${folder}`}
                title="Remove from the watch list"
                disabled={watchLocked}
                onClick={() => watch(loaded.watched.filter((item) => item !== folder))}
              >
                <X />
              </Button>
            </span>
          ))}
        </div>
      )}
      {content()}
      <LockableDialog open={removing !== undefined} onClose={closeRemove} className="sm:max-w-md">
        {removing && (
          <RemoveWorktree
            worktree={removing}
            onRemove={() => remove(removing.path)}
            onCancel={closeRemove}
            onDone={() => {
              setRemoving(undefined);
              reload();
              onChanged();
            }}
          />
        )}
      </LockableDialog>
    </>
  );
}

interface TicketSectionProps {
  group: TicketGroup;
  server: string | undefined;
  onRemove: (worktree: Worktree) => void;
}

function TicketSection({ group, server, onRemove }: TicketSectionProps) {
  return (
    <section className="grid min-w-0 shrink-0 gap-2 text-sm">
      <h2 className="font-medium">
        {group.ticket === null ? (
          "No ticket"
        ) : (
          <TicketNumber ticket={group.ticket} server={server} />
        )}
      </h2>
      <ul className="grid gap-2">
        {group.rows.map(({ repo, worktree }) => (
          <WorktreeRow
            key={worktree.path}
            worktree={worktree}
            repo={repo}
            server={server}
            onRemove={() => onRemove(worktree)}
          />
        ))}
        {group.gone.map((record) => (
          <GoneRow key={record.path} record={record} repo={record.repo} server={server} />
        ))}
      </ul>
    </section>
  );
}

interface RepoSectionProps {
  repo: WorktreeRepo;
  gone: GoneWorktree[];
  server: string | undefined;
  onRemove: (worktree: Worktree) => void;
}

function RepoSection({ repo, gone, server, onRemove }: RepoSectionProps) {
  return (
    <section className="grid min-w-0 shrink-0 gap-2 text-sm">
      <div className="flex min-w-0 flex-wrap items-center gap-2">
        <h2 className="font-mono text-xs break-all text-muted-foreground">{repo.root}</h2>
        {repo.fromSource && <Badge variant="secondary">source</Badge>}
        {repo.watched && <Badge variant="secondary">watched</Badge>}
      </div>
      <FormError message={repo.error ?? undefined} />
      <ul className="grid gap-2">
        {repo.worktrees.map((worktree) => (
          <WorktreeRow
            key={worktree.path}
            worktree={worktree}
            server={server}
            onRemove={() => onRemove(worktree)}
          />
        ))}
        {gone.map((record) => (
          <GoneRow key={record.path} record={record} server={server} />
        ))}
      </ul>
    </section>
  );
}
