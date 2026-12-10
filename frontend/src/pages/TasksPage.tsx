import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import {
  ChevronRight,
  Eye,
  EyeOff,
  Inbox,
  Loader,
  MessageSquare,
  RefreshCw,
  ServerOff,
} from "lucide-react";
import { gitlabPrompt, redminePrompt } from "@/agentPrompt";
import { CopyPromptButton } from "@/components/CopyPromptButton";
import { EmptyState } from "@/components/EmptyState";
import { EnableNotifications } from "@/components/EnableNotifications";
import { ErrorBanner } from "@/components/ErrorBanner";
import { FormError } from "@/components/FormError";
import { PageHeading } from "@/components/PageHeading";
import { RedmineDrawer, type DrawerIssue } from "@/components/RedmineDrawer";
import { LoadedSubtasks, RedmineSearchResults } from "@/components/RedmineSearchResults";
import { TaskItemRow } from "@/components/TaskItemRow";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardAction,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { useRequest } from "@/hooks/useRequest";
import { taskSourceLabels, useRedmineIssues, useTaskItems, type Tasks } from "@/hooks/useTasks";
import { parentLabel } from "@/parentLabel";
import { matchesSearch } from "@/redmineSearch";
import { deadline, formatDate, timeAgo } from "@/taskTime";
import type {
  ListedTaskItem,
  MrRole,
  MrRoles,
  RedmineIssue,
  RedmineIssueInfo,
  TaskSource,
  TaskSourceName,
} from "@/types";

const mrRoleLabels: Record<MrRole, string> = {
  author: "Author",
  reviewer: "Reviewer",
  assignee: "Assignee",
};

const allMrRoles: MrRoles = { author: true, reviewer: true, assignee: true };

/** Items of the same merge request or issue, which is their address without the anchor. */
function groupItems(items: ListedTaskItem[]): [string, ListedTaskItem[]][] {
  const groups = new Map<string, ListedTaskItem[]>();
  for (const item of items) {
    const [page = item.url] = item.url.split("#");
    const group = groups.get(page);
    if (group) group.push(item);
    else groups.set(page, [item]);
  }
  return [...groups];
}

function hasAddress(source: TaskSource): boolean {
  return Boolean(source.source === "gitlab" ? source.host : source.url);
}

function isConfigured(source: TaskSource): boolean {
  if (!source.enabled || !hasAddress(source)) return false;
  return source.source === "gitlab" || Boolean(source.tokenSet);
}

interface TasksPageProps {
  tasks: Tasks;
  tab: TaskSourceName | undefined;
  /** Address of a Redmine issue whose drawer opens when the page is navigated to. */
  issue?: string;
  /** Counts up with every navigation, so the same issue can be asked for again. */
  visit?: number;
  /** The drawer took the requested issue, so the page state can drop it. */
  onIssueConsumed?: () => void;
  onTabChange: (tab: TaskSourceName) => void;
}

export function TasksPage({ tasks, tab, issue, visit, onIssueConsumed, onTabChange }: TasksPageProps) {
  const { sources, loadError, reload } = tasks;
  useEffect(() => {
    void reload();
  }, [reload]);
  return (
    <>
      <PageHeading title="Tasks" description="News from GitLab and Redmine.">
        <EnableNotifications />
      </PageHeading>
      {!sources ? (
        <EmptyState
          icon={loadError ? ServerOff : Loader}
          title={loadError ? "Cannot load the tasks" : "Loading"}
          description={loadError ?? "Connecting to the background service…"}
        />
      ) : (
        <Tabs
          value={tab ?? sources[0]?.source}
          onValueChange={(value) => onTabChange(value as TaskSourceName)}
        >
          <TabsList aria-label="Sources">
            {sources.map(({ source, unseen }) => (
              <TabsTrigger key={source} value={source}>
                {taskSourceLabels[source]}
                {unseen > 0 && (
                  <Badge variant="secondary">
                    {unseen}
                    <span className="sr-only"> unseen</span>
                  </Badge>
                )}
              </TabsTrigger>
            ))}
          </TabsList>
          {sources.map((source) => (
            <TabsContent key={source.source} value={source.source}>
              <SourceTab
                source={source}
                tasks={tasks}
                issue={issue}
                visit={visit}
                onIssueConsumed={onIssueConsumed}
              />
            </TabsContent>
          ))}
        </Tabs>
      )}
    </>
  );
}

function SourceTab({
  source,
  tasks,
  issue,
  visit,
  onIssueConsumed,
}: {
  source: TaskSource;
  tasks: Tasks;
  issue?: string;
  visit?: number;
  onIssueConsumed?: () => void;
}) {
  const [editing, setEditing] = useState(false);
  const [showHidden, setShowHidden] = useState(false);
  /** Redmine only: filters the saved cards while typed. */
  const [search, setSearch] = useState("");
  /** Redmine only: keeps the saved cards with these statuses; empty means all. */
  const [statuses, setStatuses] = useState<string[]>([]);
  /** What Redmine itself was last asked; `run` makes the same text ask again. */
  const [asked, setAsked] = useState<{ query: string; run: number }>();
  const switchId = useId();
  const configured = isConfigured(source);
  const name = source.source;
  const refetching = tasks.refetching.has(name);

  function changeSearch(value: string) {
    setSearch(value);
    if (!value.trim()) setAsked(undefined);
  }

  function searchRedmine(event: FormEvent) {
    event.preventDefault();
    const query = search.trim();
    if (query) setAsked((last) => ({ query, run: (last?.run ?? 0) + 1 }));
  }

  // The card stays the first child, so that its own error survives the list appearing.
  return (
    <>
      {(!configured || editing) && (
        <SetupCard
          source={source}
          tasks={tasks}
          onSaved={() => setEditing(false)}
          onCancel={configured ? () => setEditing(false) : undefined}
        />
      )}
      {/* Saved items stay reachable while the token is missing. */}
      {hasAddress(source) && !(configured && editing) && (
        <>
          <div className="flex flex-wrap items-center gap-3">
            <Button onClick={() => void tasks.refetch(name)} disabled={refetching}>
              <RefreshCw className={refetching ? "animate-spin" : undefined} />
              {refetching ? "Refetching…" : "Refetch"}
            </Button>
            <span className="text-sm text-muted-foreground">
              {source.lastRefetchAt
                ? `Last refetch ${timeAgo(source.lastRefetchAt)}`
                : "Not refetched yet"}
            </span>
            <div className="ml-auto flex flex-wrap items-center gap-3">
              {name === "redmine" && (
                <>
                  <form role="search" onSubmit={searchRedmine} className="flex items-center gap-2">
                    <Input
                      type="search"
                      aria-label="Search tickets"
                      placeholder="Title or #number"
                      className="w-56"
                      value={search}
                      onChange={(event) => changeSearch(event.target.value)}
                    />
                    <Button type="submit" variant="outline" disabled={!search.trim()}>
                      Search Redmine
                    </Button>
                  </form>
                  <StatusFilter
                    includeHidden={showHidden}
                    statuses={statuses}
                    onChange={setStatuses}
                    tasks={tasks}
                  />
                </>
              )}
              <div className="flex items-center gap-2">
                <Switch id={switchId} checked={showHidden} onCheckedChange={setShowHidden} />
                <Label htmlFor={switchId}>Show hidden</Label>
              </div>
              <Button
                variant="outline"
                disabled={source.unseen === 0}
                onClick={() => void tasks.markAllSeen(name)}
              >
                Mark all seen
              </Button>
              {configured && (
                <Button variant="ghost" onClick={() => setEditing(true)}>
                  Edit connection
                </Button>
              )}
            </div>
          </div>
          <ErrorBanner message={tasks.errors[name] ?? source.lastError} />
          {name === "redmine" ? (
            <IssueList
              server={source.url}
              includeHidden={showHidden}
              search={search}
              statuses={statuses}
              asked={asked}
              tasks={tasks}
              issue={issue}
              visit={visit}
              onIssueConsumed={onIssueConsumed}
            />
          ) : (
            <ItemList source={name} includeHidden={showHidden} tasks={tasks} />
          )}
        </>
      )}
    </>
  );
}

function statusLabel(statuses: string[]): string {
  if (statuses.length === 0) return "Status: All";
  if (statuses.length <= 2) return `Status: ${statuses.join(", ")}`;
  return `Status: ${statuses.length} selected`;
}

interface StatusFilterProps {
  includeHidden: boolean;
  statuses: string[];
  onChange: (statuses: string[]) => void;
  tasks: Tasks;
}

/** Offers the statuses of the loaded cards; a selected one stays listed even when no card has it now. */
function StatusFilter({ includeHidden, statuses, onChange, tasks }: StatusFilterProps) {
  const { data: issues } = useRedmineIssues(includeHidden, tasks.revision);
  const known = issues?.flatMap((issue) => (issue.status ? [issue.status] : [])) ?? [];
  const options = [...new Set([...known, ...statuses])].sort((a, b) => a.localeCompare(b));

  return (
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger asChild>
        <Button variant="outline">{statusLabel(statuses)}</Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <DropdownMenuItem onSelect={() => onChange([])}>All</DropdownMenuItem>
        <DropdownMenuSeparator />
        {options.map((status) => (
          <DropdownMenuCheckboxItem
            key={status}
            checked={statuses.includes(status)}
            // Keeps the menu open, so that several statuses can be picked.
            onSelect={(event) => event.preventDefault()}
            onCheckedChange={(checked) =>
              onChange(checked ? [...statuses, status] : statuses.filter((s) => s !== status))
            }
          >
            {status}
          </DropdownMenuCheckboxItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

interface ItemListProps {
  source: TaskSourceName;
  includeHidden: boolean;
  tasks: Tasks;
}

/** Hides a card, or brings a hidden one back. */
function HideButton({ hidden, onClick }: { hidden: boolean; onClick: () => void }) {
  const Icon = hidden ? Eye : EyeOff;
  return (
    <Button variant="ghost" size="sm" onClick={onClick}>
      <Icon />
      {hidden ? "Unhide" : "Hide"}
    </Button>
  );
}

function NothingNew() {
  return (
    <EmptyState
      icon={Inbox}
      title="Nothing new"
      description="Press Refetch to look for news since the last time."
    />
  );
}

function ItemList({ source, includeHidden, tasks }: ItemListProps) {
  const { data: items, error } = useTaskItems(source, tasks.revision);

  if (error) return <ErrorBanner message={error} />;
  if (!items) return <p className="text-sm text-muted-foreground">Loading…</p>;
  const listed = includeHidden ? items : items.filter((item) => !item.hidden);
  if (listed.length === 0) return <NothingNew />;

  return groupItems(listed).map(([page, group]) => {
    // The newest item has the current title.
    const [latest] = group;
    // Rows saved before roles were read have none.
    const role = group.find((item) => item.role)?.role;
    return (
      <Card key={page} size="sm" className="shrink-0">
        <CardHeader>
          <CardTitle className="[overflow-wrap:anywhere]">{latest?.title}</CardTitle>
          <CardDescription className="flex flex-wrap items-center gap-2">
            {latest?.project}
            {role && <Badge variant="secondary">{mrRoleLabels[role]}</Badge>}
          </CardDescription>
          <CardAction className="flex gap-1">
            <CopyPromptButton text={gitlabPrompt(page, group)} />
            <HideButton
              hidden={Boolean(latest?.hidden)}
              onClick={() => void tasks.setCardHidden(source, page, !latest?.hidden)}
            />
          </CardAction>
        </CardHeader>
        <CardContent>
          <ul className="divide-y">
            {group.map((item) => (
              <TaskItemRow
                key={item.id}
                item={item}
                onSeen={() => void tasks.markSeen(source, [item.id])}
              />
            ))}
          </ul>
        </CardContent>
      </Card>
    );
  });
}

interface IssueListProps {
  /** The saved Redmine address. */
  server: string | undefined;
  includeHidden: boolean;
  search: string;
  statuses: string[];
  asked: { query: string; run: number } | undefined;
  tasks: Tasks;
  /** Opens the drawer of this issue once per navigation. */
  issue?: string;
  visit?: number;
  /** Called once the requested issue is taken, so it cannot open again after a remount. */
  onIssueConsumed?: () => void;
}

/** The issue in the drawer; `found` is set when it was opened from a search result or subtask row. */
interface OpenIssue {
  url: string;
  found?: RedmineIssueInfo;
}

function IssueList({
  server,
  includeHidden,
  search,
  statuses,
  asked,
  tasks,
  issue: requested,
  visit,
  onIssueConsumed,
}: IssueListProps) {
  const { data: issues, error } = useRedmineIssues(includeHidden, tasks.revision);
  // A search result may be a hidden card, which is saved too.
  const { data: allIssues } = useRedmineIssues(true, tasks.revision);
  const saved = new Map(allIssues?.map((issue) => [issue.url, issue]));
  const [open, setOpen] = useState<OpenIssue | undefined>(
    requested ? { url: requested } : undefined,
  );
  // Opened from outside (the bell) while this list is already shown: once per navigation.
  const lastVisit = useRef(visit);
  useEffect(() => {
    if (visit === lastVisit.current) return;
    lastVisit.current = visit;
    if (requested) setOpen({ url: requested });
  }, [visit, requested]);
  // The request is used (initial state or the effect above): drop it from the page state.
  useEffect(() => {
    if (requested) onIssueConsumed?.();
  }, [requested, onIssueConsumed]);
  // Gets the focus back when the drawer closes.
  const opener = useRef<HTMLElement>(null);
  // Cards with open subtasks, kept here because a card unmounts while the list loads or is filtered.
  const [expandedCards, setExpandedCards] = useState<ReadonlySet<string>>(new Set<string>());

  function toggleSubtasks(url: string) {
    setExpandedCards((current) => {
      const next = new Set(current);
      if (!next.delete(url)) next.add(url);
      return next;
    });
  }

  function openIssue(issue: OpenIssue, from: HTMLElement) {
    opener.current = from;
    setOpen(issue);
  }

  function openFound(found: RedmineIssueInfo, from: HTMLElement) {
    openIssue({ url: found.url, found }, from);
  }

  // The drawer stays while the list loads again for another filter.
  const lastIssues = useRef(issues);
  if (issues) lastIssues.current = issues;
  // Once its card left the loaded list the issue is closed, so that it cannot come back alone.
  if (open && !open.found && issues && !issues.some((issue) => issue.url === open.url)) {
    setOpen(undefined);
  }

  function drawerIssue(): DrawerIssue | undefined {
    if (!open) return undefined;
    if (!open.found) return lastIssues.current?.find((issue) => issue.url === open.url);
    const unsaved = { newNotes: 0, newNoteAuthors: [], hidden: false, items: [], unsaved: true };
    return saved.get(open.url) ?? { ...open.found, ...unsaved };
  }

  function list() {
    if (error) return <ErrorBanner message={error} />;
    if (!issues) return <p className="text-sm text-muted-foreground">Loading…</p>;
    const matching = issues.filter(
      (issue) =>
        matchesSearch(issue, search) &&
        (statuses.length === 0 || (issue.status !== undefined && statuses.includes(issue.status))),
    );
    if (matching.length === 0) {
      if (!search.trim() && statuses.length === 0) return <NothingNew />;
      return <p className="text-sm text-muted-foreground">No matching tickets</p>;
    }
    return matching.map((issue) => (
      <IssueCard
        key={issue.url}
        issue={issue}
        tasks={tasks}
        onOpen={(from) => openIssue({ url: issue.url }, from)}
        saved={saved}
        // Only the server that is connected now can be asked, as in the drawer.
        live={issue.url === `${server}/issues/${issue.id}`}
        expanded={expandedCards.has(issue.url)}
        onToggle={() => toggleSubtasks(issue.url)}
        onOpenSubtask={openFound}
      />
    ));
  }

  return (
    <>
      {list()}
      {asked && (
        <RedmineSearchResults
          key={asked.run}
          query={asked.query}
          saved={saved}
          onOpen={openFound}
        />
      )}
      <RedmineDrawer
        // A card that left the list, by hiding it, closes its drawer.
        issue={drawerIssue()}
        server={server}
        tasks={tasks}
        opener={opener}
        onClose={() => setOpen(undefined)}
      />
    </>
  );
}

/** Up to two names, then how many more. */
function authorNames(authors: string[]): string {
  const rest = authors.length > 2 ? ` +${authors.length - 2}` : "";
  return `${authors.slice(0, 2).join(", ")}${rest}`;
}

interface IssueCardProps {
  issue: RedmineIssue;
  tasks: Tasks;
  onOpen: (opener: HTMLElement) => void;
  /** The saved cards by address, hidden ones too. */
  saved: ReadonlyMap<string, RedmineIssue>;
  /** Whether the card is of the connected server, so its subtasks can be asked for. */
  live: boolean;
  /** Whether the subtasks are shown. */
  expanded: boolean;
  onToggle: () => void;
  onOpenSubtask: (issue: RedmineIssueInfo, opener: HTMLElement) => void;
}

function IssueCard({
  issue,
  tasks,
  onOpen,
  saved,
  live,
  expanded,
  onToggle,
  onOpenSubtask,
}: IssueCardProps) {
  const { parent, status, dueDate, newNotes, newNoteAuthors } = issue;
  const unread = newNotes > 0 || issue.items.some((item) => !item.seenAt);
  const due = dueDate ? deadline(dueDate) : undefined;

  // The subtasks stay outside the card, whose overlay would cover them.
  return (
    <div className="flex shrink-0 flex-col gap-1">
      <Card size="sm" className="relative hover:bg-muted/50">
        <CardHeader className="[overflow-wrap:anywhere]">
          <div className="flex min-w-0 items-start gap-2">
            {live ? (
              <Button
                variant="ghost"
                size="icon-sm"
                // Above the overlay of the title button.
                className="relative z-10 -my-1"
                aria-expanded={expanded}
                aria-label={`Subtasks of #${issue.id}`}
                onClick={onToggle}
              >
                <ChevronRight className={expanded ? "rotate-90" : undefined} />
              </Button>
            ) : (
              // Keeps the text in line with the cards that have the button.
              <span aria-hidden className="w-7 shrink-0" />
            )}
            <div className="flex min-w-0 flex-col gap-1">
              {parent && (
                <div className="text-muted-foreground">
                  {parentLabel(parent)}
                </div>
              )}
              <CardTitle className="flex items-start gap-2 font-normal">
                {unread && (
                  <span aria-hidden className="mt-1.5 size-2 shrink-0 rounded-full bg-primary" />
                )}
                {/* Its overlay makes the whole card open the drawer. */}
                <button
                  type="button"
                  data-issue-url={issue.url}
                  className="text-left outline-none after:absolute after:inset-0 after:rounded-xl focus-visible:after:ring-3 focus-visible:after:ring-ring/50 focus-visible:after:ring-inset"
                  onClick={(event) => onOpen(event.currentTarget)}
                >
                  {unread && <span className="sr-only">Unread:</span>}
                  #{issue.id} {issue.subject}
                </button>
              </CardTitle>
              {(status || due) && (
                <div className="flex flex-wrap items-center gap-1.5 text-muted-foreground">
                  {status && <Badge variant="secondary">{status}</Badge>}
                  {status && due && <span aria-hidden>·</span>}
                  {dueDate && due && (
                    <span className={due.past ? "text-destructive" : undefined}>
                      Due {formatDate(dueDate).slice(0, 5)} ({due.distance})
                    </span>
                  )}
                </div>
              )}
              {newNotes > 0 && (
                <div className="flex items-center gap-1.5">
                  <MessageSquare aria-hidden className="size-4 shrink-0 text-muted-foreground" />
                  <span>
                    {newNotes} new {newNotes === 1 ? "note" : "notes"}
                    {newNoteAuthors.length > 0 && ` · ${authorNames(newNoteAuthors)}`}
                  </span>
                </div>
              )}
            </div>
          </div>
          <CardAction className="relative flex gap-1">
            <CopyPromptButton text={redminePrompt(issue)} />
            <HideButton
              hidden={issue.hidden}
              onClick={() => void tasks.setCardHidden("redmine", issue.url, !issue.hidden)}
            />
          </CardAction>
        </CardHeader>
      </Card>
      {live && expanded && (
        <div className="pl-6">
          <LoadedSubtasks issueId={issue.id} saved={saved} onOpen={onOpenSubtask} />
        </div>
      )}
    </div>
  );
}

interface SetupCardProps {
  source: TaskSource;
  tasks: Tasks;
  onSaved: () => void;
  /** Missing when there is nothing to go back to. */
  onCancel: (() => void) | undefined;
}

function SetupCard({ source, tasks, onSaved, onCancel }: SetupCardProps) {
  const redmine = source.source === "redmine";
  const [address, setAddress] = useState((redmine ? source.url : source.host) ?? "");
  const [token, setToken] = useState("");
  const [roles, setRoles] = useState(source.roles ?? allMrRoles);
  const { busy, error, run } = useRequest();
  const addressId = useId();
  const tokenId = useId();
  // A token belongs to one URL (compared as the service saves it): another one needs its own.
  const tokenKept = source.tokenSet && address.trim().replace(/\/+$/, "") === source.url;
  const tokenMissing = redmine && !tokenKept && !token.trim();
  const unencrypted = redmine && address.trim().startsWith("http://");
  // The service refuses a change of a source while it refetches it.
  const refetching = tasks.refetching.has(source.source);

  function submit(event: FormEvent) {
    event.preventDefault();
    const value = address.trim();
    const settings = redmine
      ? { enabled: true, url: value }
      : { enabled: true, host: value, roles };
    void run(
      () => tasks.saveSource(source.source, settings, token.trim() || undefined),
      () => {
        setToken("");
        onSaved();
      },
    );
  }

  return (
    <Card className="max-w-2xl shrink-0">
      <CardHeader>
        <CardTitle>Connect {taskSourceLabels[source.source]}</CardTitle>
        <CardDescription>
          {redmine
            ? "devops-hub only reads. The API token is kept in the macOS Keychain."
            : "devops-hub uses the login of the glab command on this Mac, and only reads."}
        </CardDescription>
      </CardHeader>
      <CardContent>
        <form onSubmit={submit} className="flex flex-col gap-3">
          <div className="grid gap-1.5">
            <Label htmlFor={addressId}>{redmine ? "URL" : "Host"}</Label>
            <Input
              id={addressId}
              value={address}
              onChange={(event) => setAddress(event.target.value)}
              placeholder={redmine ? "https://redmine.example.com" : "gitlab.oneros.io"}
              spellCheck={false}
            />
            {unencrypted && (
              <p className="text-xs text-destructive">
                With http:// the API token is sent unencrypted. Use https:// if the server has it.
              </p>
            )}
          </div>
          {!redmine && (
            <fieldset className="grid gap-1.5">
              <legend className="mb-1.5 text-sm font-medium">
                Open merge requests where I am
              </legend>
              <div className="flex flex-wrap gap-4">
                {(Object.keys(mrRoleLabels) as MrRole[]).map((role) => (
                  <label key={role} className="flex items-center gap-2 text-sm">
                    <input
                      type="checkbox"
                      checked={roles[role]}
                      onChange={(event) => setRoles({ ...roles, [role]: event.target.checked })}
                    />
                    {mrRoleLabels[role]}
                  </label>
                ))}
              </div>
            </fieldset>
          )}
          {redmine && (
            <div className="grid gap-1.5">
              <Label htmlFor={tokenId}>API token</Label>
              {source.tokenSet && (
                <p className="flex flex-wrap items-center gap-2 text-sm">
                  Token saved in Keychain
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={busy || refetching}
                    onClick={() => void run(tasks.removeToken, () => {})}
                  >
                    Remove
                  </Button>
                </p>
              )}
              <Input
                id={tokenId}
                type="password"
                autoComplete="new-password"
                value={token}
                onChange={(event) => setToken(event.target.value)}
                placeholder={tokenKept ? "Leave empty to keep the saved token" : undefined}
                required={!tokenKept}
              />
              <p className="text-xs text-muted-foreground">Find it on /my/account.</p>
            </div>
          )}
          <FormError message={error} />
          {refetching && (
            <p className="text-xs text-muted-foreground">
              Refetching. You can save or delete when it finishes.
            </p>
          )}
          <div className="flex gap-2">
            <Button type="submit" disabled={busy || refetching || !address.trim() || tokenMissing}>
              {source.enabled ? "Save" : "Enable"}
            </Button>
            {onCancel && (
              <Button type="button" variant="ghost" onClick={onCancel}>
                Cancel
              </Button>
            )}
          </div>
        </form>
      </CardContent>
    </Card>
  );
}
