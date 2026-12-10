import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "@/api/client";
import { showNotification } from "@/notifications";
import type { TaskSource, TaskSourceName } from "@/types";

export const taskSourceLabels: Record<TaskSourceName, string> = {
  gitlab: "GitLab",
  redmine: "Redmine",
};

const REFETCH_AFTER_MS = 10 * 60_000;
const CHECK_EVERY_MS = 60_000;

function isDue({ source, enabled, tokenSet, lastRefetchAt }: TaskSource): boolean {
  if (!enabled || (source === "redmine" && !tokenSet)) return false;
  return lastRefetchAt === undefined || Date.now() - lastRefetchAt >= REFETCH_AFTER_MS;
}

/** What started an action on a source. */
type Trigger = "action" | "refetch" | "autoRefetch";

/**
 * The sources of the Tasks menu and what can be done with them. Used once for the whole app,
 * so the sidebar count and a running refetch survive page changes. While the page is open a
 * timer refetches the sources that are due and notifies about news. No events from the service.
 */
export function useTasks(online: boolean, onOpenSource: (source: TaskSourceName) => void) {
  const [sources, setSources] = useState<TaskSource[]>();
  const [loadError, setLoadError] = useState<string>();
  const [refetching, setRefetching] = useState<ReadonlySet<TaskSourceName>>(new Set());
  /** Failures of the last action on a source, including ones the service does not keep. */
  const [errors, setErrors] = useState<Partial<Record<TaskSourceName, string>>>({});
  /** Counts up when item lists should be loaded again. */
  const [revision, setRevision] = useState(0);
  const latestLoad = useRef(0);
  /** Like `refetching`, but current at once: the timer must not start a second refetch. */
  const running = useRef(new Set<TaskSourceName>());
  /** Sources whose entry in `errors` came from a refetch. */
  const refetchErrors = useRef(new Set<TaskSourceName>());
  /** When the last automatic refetch of a source failed. */
  const autoFailedAt = useRef(new Map<TaskSourceName, number>());

  /** Returns what it read, also when a later load has taken over. */
  const reload = useCallback(async () => {
    const id = (latestLoad.current += 1);
    setRevision((current) => current + 1);
    try {
      const loaded = await api.listTaskSources();
      if (id !== latestLoad.current) return loaded;
      setSources(loaded);
      setLoadError(undefined);
      return loaded;
    } catch (error) {
      if (id === latestLoad.current) setLoadError(api.errorMessage(error));
    }
  }, []);

  useEffect(() => {
    void reload();
    window.addEventListener("focus", reload);
    return () => window.removeEventListener("focus", reload);
  }, [reload]);

  // A restarted service is noticed here, also when the window never lost focus.
  useEffect(() => {
    if (online) void reload();
  }, [online, reload]);

  /** Runs an action of a source page; a failure is shown there. */
  const act = useCallback(
    async (source: TaskSourceName, run: () => Promise<unknown>, trigger: Trigger = "action") => {
      const clearError = () => setErrors((current) => ({ ...current, [source]: undefined }));
      // The user did not ask for an automatic refetch: it must not remove what they have to read.
      if (trigger !== "autoRefetch") clearError();
      try {
        await run();
        if (trigger === "autoRefetch" && refetchErrors.current.has(source)) clearError();
      } catch (error) {
        if (trigger === "action") refetchErrors.current.delete(source);
        else refetchErrors.current.add(source);
        setErrors((current) => ({ ...current, [source]: api.errorMessage(error) }));
      }
      return reload();
    },
    [reload],
  );

  /** `newItems` is missing when the refetch failed. */
  const refetch = useCallback(
    async (source: TaskSourceName, trigger: "refetch" | "autoRefetch" = "refetch") => {
      running.current.add(source);
      setRefetching((current) => new Set(current).add(source));
      let newItems: number | undefined;
      const run = async () => {
        ({ newItems } = await api.refetchTaskSource(source));
      };
      const loaded = await act(source, run, trigger);
      running.current.delete(source);
      setRefetching((current) => {
        const next = new Set(current);
        next.delete(source);
        return next;
      });
      return { newItems, unseen: loaded?.find((item) => item.source === source)?.unseen };
    },
    [act],
  );

  /** A refetch the user did not ask for, so its news are notified. */
  const autoRefetch = useCallback(
    async (before: TaskSource, open: () => void) => {
      const { source } = before;
      const { newItems, unseen } = await refetch(source, "autoRefetch");
      if (newItems === undefined) {
        autoFailedAt.current.set(source, Date.now());
        return;
      }
      // A new Redmine note is not an item: only the unseen count shows it.
      const risen = source === "redmine" && unseen !== undefined ? unseen - before.unseen : 0;
      const count = Math.max(newItems, risen);
      if (count > 0) showNotification(`${taskSourceLabels[source]}: ${count} new`, open);
    },
    [refetch],
  );

  // What the timer calls, so that a new render does not restart it.
  const openSource = useRef(onOpenSource);
  useEffect(() => {
    openSource.current = onOpenSource;
  });

  const loaded = sources !== undefined;
  useEffect(() => {
    if (!loaded) return;
    const check = async () => {
      // Read fresh: another tab may have refetched, which moves both the due time and `unseen`.
      let current: TaskSource[];
      try {
        current = await api.listTaskSources();
      } catch {
        return; // The next tick tries again.
      }
      for (const item of current) {
        const failedAt = autoFailedAt.current.get(item.source);
        if (failedAt !== undefined && Date.now() - failedAt < REFETCH_AFTER_MS) continue;
        if (running.current.has(item.source) || !isDue(item)) continue;
        void autoRefetch(item, () => openSource.current(item.source));
      }
    };
    // At once too: the page may be opened long after the last refetch.
    void check();
    const timer = window.setInterval(check, CHECK_EVERY_MS);
    return () => window.clearInterval(timer);
  }, [loaded, autoRefetch]);

  const markSeen = useCallback(
    (source: TaskSourceName, ids: string[]) => act(source, () => api.markTaskItemsSeen(ids)),
    [act],
  );

  const markAllSeen = useCallback(
    (source: TaskSourceName) => act(source, () => api.markAllTaskItemsSeen(source)),
    [act],
  );

  const markNotesSeen = useCallback(
    (issueId: number, noteId: number) =>
      act("redmine", () => api.markRedmineNotesSeen(issueId, noteId)),
    [act],
  );

  const setCardHidden = useCallback(
    (source: TaskSourceName, url: string, hidden: boolean) =>
      act(source, () => (hidden ? api.hideTaskCard : api.unhideTaskCard)(source, url)),
    [act],
  );

  /** Rejects with a message, for the form. A token is saved after the address it belongs to. */
  const saveSource = useCallback(
    async (source: TaskSourceName, settings: api.TaskSourceSettings, token?: string) => {
      try {
        await api.saveTaskSource(source, settings);
        if (token) await api.saveRedmineToken(token);
        setErrors((current) => ({ ...current, [source]: undefined }));
      } finally {
        await reload();
      }
    },
    [reload],
  );

  const removeToken = useCallback(async () => {
    await api.removeRedmineToken();
    await reload();
  }, [reload]);

  return {
    sources,
    loadError,
    unseen: sources?.reduce((total, source) => total + source.unseen, 0) ?? 0,
    refetching,
    errors,
    revision,
    reload,
    refetch,
    markSeen,
    markAllSeen,
    markNotesSeen,
    setCardHidden,
    saveSource,
    removeToken,
  };
}

export type Tasks = ReturnType<typeof useTasks>;

/** Loads again when `revision` changes. `data` is undefined until loaded. */
function useLoaded<T>(key: string, load: () => Promise<T>, revision: number | string) {
  const [loaded, setLoaded] = useState<{ key: string; data?: T; error?: string }>();

  useEffect(() => {
    let stale = false;
    load().then(
      (data) => {
        if (!stale) setLoaded({ key, data });
      },
      (error: unknown) => {
        if (!stale) setLoaded({ key, error: api.errorMessage(error) });
      },
    );
    return () => {
      stale = true;
    };
  }, [key, load, revision]);

  // What was loaded for another filter is not shown for this one.
  return loaded?.key === key ? { data: loaded.data, error: loaded.error } : {};
}

/** The items of one source, newest first. */
export function useTaskItems(
  source: TaskSourceName,
  revision: number | string,
  unseenOnly = false,
) {
  const load = useCallback(() => api.listTaskItems(source, unseenOnly), [source, unseenOnly]);
  return useLoaded(`${source}:${unseenOnly}`, load, revision);
}

export function useRedmineIssues(includeHidden: boolean, revision: number | string) {
  const load = useCallback(() => api.listRedmineIssues(includeHidden), [includeHidden]);
  return useLoaded(`${includeHidden}`, load, revision);
}

/** Asks Redmine once; mount again to search again. */
export function useRedmineSearch(query: string) {
  const load = useCallback(() => api.searchRedmine(query), [query]);
  return useLoaded(query, load, 0);
}

/** `issueId` missing: nothing is asked for. */
export function useRedmineChildren(issueId: number | undefined) {
  const load = useCallback(
    () => (issueId === undefined ? Promise.resolve(undefined) : api.listRedmineChildren(issueId)),
    [issueId],
  );
  return useLoaded(`${issueId}`, load, 0);
}

/** `issueId` missing: nothing is asked for. */
export function useRedmineIssue(issueId: number | undefined, revision: string) {
  const load = useCallback(
    () => (issueId === undefined ? Promise.resolve(undefined) : api.getRedmineIssue(issueId)),
    [issueId],
  );
  return useLoaded(`${issueId}`, load, revision);
}
