import { useRef } from "react";
import { Bell } from "lucide-react";
import { EnableNotifications } from "@/components/EnableNotifications";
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
import { taskSourceLabels, type Tasks } from "@/hooks/useTasks";
import { processNotificationText } from "@/processNotificationText";
import { timeAgo } from "@/taskTime";
import type { ProcessNotification, TaskSourceName } from "@/types";

const MAX_ROWS = 50;

interface NotificationBellProps {
  tasks: Tasks;
  notifications: Notifications;
  onOpenTasks: (source: TaskSourceName) => void;
  onOpenService: (notification: ProcessNotification) => void;
}

export function NotificationBell({
  tasks,
  notifications,
  onOpenTasks,
  onOpenService,
}: NotificationBellProps) {
  const count = tasks.unseen + notifications.unread;
  const news = tasks.sources?.filter((source) => source.unseen > 0) ?? [];
  const events = notifications.items.slice(0, MAX_ROWS - news.length);
  const permission = useNotificationPermission();
  // A chosen row leads elsewhere, so the focus must not come back to the bell.
  const leaving = useRef(false);

  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          variant="outline"
          size="icon"
          className="relative"
          aria-label={count > 0 ? `Thông báo: ${count}` : "Thông báo"}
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
      <DropdownMenuContent
        align="end"
        className="w-80"
        onCloseAutoFocus={(event) => {
          if (leaving.current) event.preventDefault();
          leaving.current = false;
        }}
      >
        {news.map(({ source, unseen }) => (
          <DropdownMenuItem
            key={source}
            className="font-semibold"
            onSelect={() => {
              leaving.current = true;
              onOpenTasks(source);
            }}
          >
            {taskSourceLabels[source]}: {unseen} tin mới
          </DropdownMenuItem>
        ))}
        {events.map((item) => (
          <DropdownMenuItem
            key={item.id}
            className="justify-between gap-3"
            onSelect={() => {
              leaving.current = true;
              if (item.readAt === null) void notifications.markRead({ ids: [item.id] });
              onOpenService(item);
            }}
          >
            <span
              className={`min-w-0 [overflow-wrap:anywhere] ${item.readAt === null ? "font-semibold" : ""}`}
            >
              {processNotificationText(item)}
            </span>
            <span className="shrink-0 text-xs text-muted-foreground">
              {timeAgo(item.createdAt)}
            </span>
          </DropdownMenuItem>
        ))}
        {news.length === 0 && events.length === 0 && (
          <DropdownMenuLabel className="text-sm font-normal">Không có thông báo</DropdownMenuLabel>
        )}
        {(news.length > 0 || events.length > 0) && <DropdownMenuSeparator />}
        <DropdownMenuItem
          disabled={notifications.unread === 0}
          onSelect={() => void notifications.markRead({ all: true })}
        >
          Đánh dấu đã đọc tất cả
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
