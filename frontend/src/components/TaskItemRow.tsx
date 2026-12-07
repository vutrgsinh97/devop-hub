import {
  Check,
  CircleDot,
  ExternalLink,
  Eye,
  FilePlus,
  MessageSquare,
  type LucideIcon,
  Workflow,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { timeAgo } from "@/taskTime";
import type { TaskItem } from "@/types";

const kindIcons: Record<TaskItem["kind"], LucideIcon> = {
  review: Eye,
  status: CircleDot,
  comment: MessageSquare,
  issue: FilePlus,
  pipeline: Workflow,
};

export function TaskItemRow({ item, onSeen }: { item: TaskItem; onSeen: () => void }) {
  const Icon = kindIcons[item.kind];
  // A comment's reason already names who wrote it.
  const actor = item.actor && !item.reason.includes(item.actor) ? item.actor : undefined;
  return (
    <li className="flex flex-wrap items-center gap-x-3 gap-y-1 py-2">
      <Icon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
      <div className="min-w-0 flex-1">
        <span className={item.seenAt ? "text-muted-foreground" : "font-medium"}>{item.reason}</span>
        <span className="text-muted-foreground">
          {actor && ` · ${actor}`}
          {" · "}
          <time dateTime={new Date(item.occurredAt).toISOString()}>{timeAgo(item.occurredAt)}</time>
        </span>
      </div>
      <Button variant="ghost" size="sm" asChild>
        <a href={item.url} target="_blank" rel="noreferrer">
          <ExternalLink />
          Open
        </a>
      </Button>
      {item.seenAt ? (
        <span className="w-16 text-center text-xs text-muted-foreground">Seen</span>
      ) : (
        <Button variant="outline" size="sm" className="w-16" onClick={onSeen}>
          <Check />
          Seen
        </Button>
      )}
    </li>
  );
}
