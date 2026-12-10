import type { BellRow } from "@/components/notification/rows";
import { DropdownMenuItem } from "@/components/ui/dropdown-menu";
import { timeAgo } from "@/taskTime";

export function NotificationRow({ row }: { row: BellRow }) {
  const { icon: Icon, tone, unread, title, repeats, source, detail, time, onSelect } = row;
  const tint = tone === "danger" ? "bg-destructive-bg" : "bg-highlight";
  // Important, so that the tint survives the text colour of a focused menu item.
  const iconColor = tone === "danger" ? "text-destructive!" : "text-primary!";

  return (
    <DropdownMenuItem className="gap-2.5 py-1.5" onSelect={onSelect}>
      <span
        aria-hidden
        className={`flex size-6.5 shrink-0 items-center justify-center rounded-md ${unread ? tint : "bg-muted"}`}
      >
        <Icon className={`size-3.5 ${unread ? iconColor : "text-muted-foreground!"}`} />
      </span>
      <span className="flex min-w-0 flex-1 flex-col">
        <span
          className={`flex gap-1.5 ${unread ? "" : "text-muted-foreground"}`}
          title={repeats > 1 ? `${title} ×${repeats}` : title}
        >
          <span className="truncate">{title}</span>
          {repeats > 1 && <span className="shrink-0">×{repeats}</span>}
        </span>
        <span className="flex gap-1 text-xs text-muted-foreground">
          <span className="truncate">{detail ? `${source} · ${detail}` : source}</span>
          <span className="shrink-0">· {timeAgo(time)}</span>
        </span>
      </span>
      {unread && <span aria-hidden className="size-2 shrink-0 rounded-full bg-primary" />}
    </DropdownMenuItem>
  );
}
