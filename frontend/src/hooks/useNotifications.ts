import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "@/api/client";
import { showNotification } from "@/notifications";
import { processNotificationText } from "@/processNotificationText";
import type { Job, ProcessNotification } from "@/types";

/**
 * The process events of the bell, newest first. The event stream drives it: `reload` when it
 * (re)connects, `receive` for each new event, which is also shown as a macOS notification, and
 * `jobChanged` for each change of a job.
 */
export function useNotifications(onOpen: (notification: ProcessNotification) => void) {
  const [items, setItems] = useState<ProcessNotification[]>([]);
  const latestLoad = useRef(0);

  const reload = useCallback(async () => {
    const id = (latestLoad.current += 1);
    try {
      const loaded = await api.listNotifications();
      if (id === latestLoad.current) setItems(loaded);
    } catch {
      // What is shown stays; the next reconnect or focus loads again.
    }
  }, []);

  // Another tab may have marked some read.
  useEffect(() => {
    window.addEventListener("focus", reload);
    return () => window.removeEventListener("focus", reload);
  }, [reload]);

  // What a clicked notification calls, so that `receive` stays the same between renders.
  const open = useRef(onOpen);
  useEffect(() => {
    open.current = onOpen;
  });

  const markRead = useCallback(
    async (which: { ids: string[] } | { all: true }) => {
      try {
        await api.markNotificationsRead(which);
      } catch {
        // The rows stay bold, which shows that they are still unread.
      }
      await reload();
    },
    [reload],
  );

  const receive = useCallback(
    (added: ProcessNotification) => {
      setItems((current) => [added, ...current.filter((item) => item.id !== added.id)]);
      // Replaces a load that is under way and may not have the new one.
      void reload();
      showNotification(processNotificationText(added), () => {
        void markRead({ ids: [added.id] });
        open.current(added);
      });
    },
    [reload, markRead],
  );

  const latestItems = useRef(items);
  useEffect(() => {
    latestItems.current = items;
  });

  /** A job that no longer waits for approval leaves nothing to do about that event. */
  const jobChanged = useCallback(
    (job: Job) => {
      if (job.state === "awaiting_approval") return;
      const ids = latestItems.current
        .filter((item) => item.kind === "job_awaiting_approval" && item.jobId === job.id)
        .filter((item) => item.readAt === null)
        .map((item) => item.id);
      if (ids.length > 0) void markRead({ ids });
    },
    [markRead],
  );

  return {
    items,
    unread: items.filter((item) => item.readAt === null).length,
    reload,
    receive,
    markRead,
    jobChanged,
  };
}

export type Notifications = ReturnType<typeof useNotifications>;
