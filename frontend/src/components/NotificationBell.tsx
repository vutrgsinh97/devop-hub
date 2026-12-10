import { useRef, useState, type KeyboardEvent } from "react";
import { Bell } from "lucide-react";
import { EnableNotifications } from "@/components/EnableNotifications";
import { NotificationRow } from "@/components/notification/NotificationRow";
import {
  bellTabs,
  NotificationTabs,
  type BellTab,
} from "@/components/notification/NotificationTabs";
import { gitlabRow, redmineRow, serviceRows, type BellRow } from "@/components/notification/rows";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { useNotificationPermission } from "@/hooks/useNotificationPermission";
import type { Notifications } from "@/hooks/useNotifications";
import { useRedmineIssues, useTaskItems, type Tasks } from "@/hooks/useTasks";
import type { ProcessNotification, RedmineIssue, TaskSourceName } from "@/types";

/** Service events listed, before repeats are grouped. */
const MAX_EVENTS = 50;
/** Rows of a news tab; the rest is behind "View all in Tasks". */
const NEWS_ROWS = 20;
/** Read service rows under the unread ones of "All". */
const READ_ROWS = 5;

function isUnread(issue: RedmineIssue): boolean {
  return issue.newNotes > 0 || issue.items.some((item) => !item.seenAt);
}

interface NotificationBellProps {
  tasks: Tasks;
  notifications: Notifications;
  onOpenTasks: (source: TaskSourceName) => void;
  /** `issue` is the address of a Redmine issue. */
  onOpenIssue: (issue: string) => void;
  onOpenService: (notification: ProcessNotification) => void;
}

export function NotificationBell({
  tasks,
  notifications,
  onOpenTasks,
  onOpenIssue,
  onOpenService,
}: NotificationBellProps) {
  const count = tasks.unseen + notifications.unread;
  const unseenOf = (name: TaskSourceName) =>
    tasks.sources?.find((source) => source.source === name)?.unseen ?? 0;
  const unread: Record<BellTab, number> = {
    all: count,
    gitlab: unseenOf("gitlab"),
    redmine: unseenOf("redmine"),
    services: notifications.unread,
  };
  const [tab, setTab] = useState<BellTab>("all");
  // The lists are read again when the menu opens and when the task data is reloaded.
  const [opened, setOpened] = useState(0);
  const revision = `${tasks.revision}:${opened}`;
  const { data: gitlabItems } = useTaskItems("gitlab", revision, true);
  const { data: redmineIssues } = useRedmineIssues(false, revision);
  const permission = useNotificationPermission();
  // A chosen row leads elsewhere, so the focus must not come back to the bell.
  const leaving = useRef(false);

  function openTasks(source: TaskSourceName) {
    leaving.current = true;
    onOpenTasks(source);
  }

  // A source without news lists nothing, even while its old list is still loaded.
  const gitlab = (unread.gitlab > 0 ? (gitlabItems ?? []) : [])
    .filter((item) => !item.hidden)
    .map((item) =>
      gitlabRow(item, () => {
        window.open(item.url, "_blank", "noopener");
        void tasks.markSeen("gitlab", [item.id]);
      }),
    );
  const redmine = (unread.redmine > 0 ? (redmineIssues ?? []) : [])
    .filter(isUnread)
    .sort((a, b) => b.updatedOn - a.updatedOn)
    .map((issue) =>
      redmineRow(issue, () => {
        leaving.current = true;
        onOpenIssue(issue.url);
      }),
    );
  const services = serviceRows(notifications.items.slice(0, MAX_EVENTS), (latest, unreadIds) => {
    leaving.current = true;
    if (unreadIds.length > 0) void notifications.markRead({ ids: unreadIds });
    onOpenService(latest);
  });

  let rows: BellRow[] = services;
  /** The news source of the tab, and how many of its news are not listed. */
  let source: TaskSourceName | undefined;
  let more = 0;
  if (tab === "all") {
    const news = [...gitlab, ...redmine, ...services.filter((row) => row.unread)];
    rows = [
      ...news.sort((a, b) => b.time - a.time),
      ...services.filter((row) => !row.unread).slice(0, READ_ROWS),
    ];
  } else if (tab !== "services") {
    source = tab;
    const listed = tab === "gitlab" ? gitlab : redmine;
    const loaded = (tab === "gitlab" ? gitlabItems : redmineIssues) !== undefined;
    rows = listed.slice(0, NEWS_ROWS);
    if (loaded) more = listed.length === 0 ? unread[tab] : listed.length - rows.length;
  }

  /** A menu blocks Tab, so Left and Right change tabs. */
  function changeTab(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    event.preventDefault();
    const step = event.key === "ArrowRight" ? 1 : bellTabs.length - 1;
    setTab(bellTabs[(bellTabs.indexOf(tab) + step) % bellTabs.length]!);
    // The focused row may be about to go away.
    event.currentTarget.focus();
  }

  return (
    <DropdownMenu
      onOpenChange={(open) => {
        if (!open) return;
        setTab("all");
        setOpened((current) => current + 1);
      }}
    >
      <DropdownMenuTrigger asChild>
        <Button
          variant="outline"
          size="icon"
          className="relative"
          aria-label={count > 0 ? `Notifications: ${count}` : "Notifications"}
        >
          <Bell />
          {count > 0 && (
            <span
              aria-hidden
              className="absolute -top-1.5 -right-1.5 min-w-4 rounded-full bg-destructive px-1 text-[0.625rem] leading-4 font-medium text-white"
            >
              {count}
            </span>
          )}
        </Button>
      </DropdownMenuTrigger>
      {/* Only the list scrolls, so the menu itself must not. */}
      <DropdownMenuContent
        align="end"
        className="flex w-96 flex-col overflow-hidden"
        onKeyDown={changeTab}
        onCloseAutoFocus={(event) => {
          if (leaving.current) event.preventDefault();
          leaving.current = false;
        }}
      >
        <div className="flex shrink-0 items-center justify-between gap-2 px-1.5">
          <span className="py-1 text-sm font-medium">Notifications</span>
          {count > 0 && (
            <DropdownMenuItem
              className="text-xs text-primary"
              onSelect={() => {
                if (notifications.unread > 0) void notifications.markRead({ all: true });
                for (const name of ["gitlab", "redmine"] as const) {
                  if (unread[name] > 0) void tasks.markAllSeen(name);
                }
              }}
            >
              Mark all as read
            </DropdownMenuItem>
          )}
        </div>
        <NotificationTabs active={tab} unread={unread} onChange={setTab} />
        {/* Keyed, so that another tab starts at the top. */}
        <div key={tab} className="max-h-[60vh] min-h-0 overflow-y-auto py-1">
          {rows.map((row) => (
            <NotificationRow key={row.key} row={row} />
          ))}
          {source && more > 0 && (
            <DropdownMenuItem
              className="text-muted-foreground"
              onSelect={() => openTasks(source)}
            >
              View all in Tasks (+{more})
            </DropdownMenuItem>
          )}
          {rows.length === 0 && unread[tab] === 0 && (
            <DropdownMenuLabel className="py-4 text-center text-sm font-normal">
              You're all caught up
            </DropdownMenuLabel>
          )}
        </div>
        <DropdownMenuSeparator />
        <DropdownMenuItem
          // Without a news tab, the source that the Tasks page opens on by itself.
          onSelect={() => openTasks(source ?? tasks.sources?.[0]?.source ?? "gitlab")}
        >
          Open Tasks
        </DropdownMenuItem>
        {/* An item whose child renders nothing still takes part in keyboard navigation. */}
        {permission === "default" && (
          <DropdownMenuItem asChild>
            <EnableNotifications variant="ghost" className="w-full justify-start font-normal" />
          </DropdownMenuItem>
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
