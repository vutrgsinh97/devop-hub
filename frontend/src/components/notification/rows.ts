import { FilePlus, GitPullRequest, Hammer, MessageSquare, TriangleAlert } from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { exitDetail, processNotificationText } from "@/processNotificationText";
import type { ListedTaskItem, ProcessNotification, RedmineIssue } from "@/types";

/** One row of the bell, whatever its source. */
export interface BellRow {
  key: string;
  icon: LucideIcon;
  /** Tint of the icon while unread. */
  tone: "danger" | "accent";
  unread: boolean;
  title: string;
  /** How many events the row stands for. */
  repeats: number;
  source: string;
  detail?: string;
  time: number;
  onSelect: () => void;
}

export function gitlabRow(item: ListedTaskItem, onSelect: () => void): BellRow {
  return {
    key: `gitlab:${item.id}`,
    icon: GitPullRequest,
    tone: "accent",
    unread: true,
    title: item.title,
    repeats: 1,
    source: "GitLab",
    detail: item.reason,
    time: item.occurredAt,
    onSelect,
  };
}

export function redmineRow(issue: RedmineIssue, onSelect: () => void): BellRow {
  const { newNotes } = issue;
  const news =
    newNotes > 0
      ? `${newNotes} new ${newNotes === 1 ? "note" : "notes"}`
      : issue.items.find((item) => !item.seenAt)?.reason;
  return {
    key: `redmine:${issue.url}`,
    icon: newNotes > 0 ? MessageSquare : FilePlus,
    tone: "accent",
    unread: true,
    title: issue.subject,
    repeats: 1,
    source: "Redmine",
    detail: news ? `#${issue.id} · ${news}` : `#${issue.id}`,
    time: issue.updatedOn,
    onSelect,
  };
}

/**
 * Events of the same service, kind and read state share a row. `events` is newest first, so
 * the first of a group gives its text and time, and the rows stay newest first.
 */
export function serviceRows(
  events: ProcessNotification[],
  onSelect: (latest: ProcessNotification, unreadIds: string[]) => void,
): BellRow[] {
  const groups = new Map<string, [ProcessNotification, ...ProcessNotification[]]>();
  for (const event of events) {
    const key = `${event.serviceId}:${event.kind}:${event.readAt === null}`;
    const group = groups.get(key);
    if (group) group.push(event);
    else groups.set(key, [event]);
  }
  return Array.from(groups, ([key, group]) => {
    const [latest] = group;
    const unread = latest.readAt === null;
    return {
      key: `service:${key}`,
      icon: latest.kind === "build_failed" ? Hammer : TriangleAlert,
      tone: "danger",
      unread,
      title: processNotificationText(latest),
      repeats: group.length,
      source: "Services",
      detail: latest.detail ? exitDetail(latest) : undefined,
      time: latest.createdAt,
      onSelect: () => onSelect(latest, unread ? group.map((event) => event.id) : []),
    };
  });
}
