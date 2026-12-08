import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "@/api/client";
import { showNotification } from "@/notifications";
import { processNotificationText } from "@/processNotificationText";
import type { ProcessNotification } from "@/types";

/**
 * The process events of the bell, newest first. The event stream drives it: `reload` when it
 * (re)connects and `receive` for each new event, which is also shown as a macOS notification.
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

  return {
    items,
    unread: items.filter((item) => item.readAt === null).length,
    reload,
    receive,
    markRead,
  };
}

export type Notifications = ReturnType<typeof useNotifications>;
