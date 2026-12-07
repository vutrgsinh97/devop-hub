import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "@/api/client";
import type { TaskSource, TaskSourceName } from "@/types";

/**
 * The sources of the Tasks menu and what can be done with them. Used once for the whole app,
 * so the sidebar count and a running refetch survive page changes. No polling, no events.
 */
export function useTasks(online: boolean) {
  const [sources, setSources] = useState<TaskSource[]>();
  const [loadError, setLoadError] = useState<string>();
  const [refetching, setRefetching] = useState<ReadonlySet<TaskSourceName>>(new Set());
  /** Failures of the last action on a source, including ones the service does not keep. */
  const [errors, setErrors] = useState<Partial<Record<TaskSourceName, string>>>({});
  /** Counts up when item lists should be loaded again. */
  const [revision, setRevision] = useState(0);
  const latestLoad = useRef(0);

  const reload = useCallback(async () => {
    const id = (latestLoad.current += 1);
    setRevision((current) => current + 1);
    try {
      const loaded = await api.listTaskSources();
      if (id !== latestLoad.current) return;
      setSources(loaded);
      setLoadError(undefined);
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
    async (source: TaskSourceName, run: () => Promise<unknown>) => {
      setErrors((current) => ({ ...current, [source]: undefined }));
      try {
        await run();
      } catch (error) {
        setErrors((current) => ({ ...current, [source]: api.errorMessage(error) }));
      }
      await reload();
    },
    [reload],
  );

  const refetch = useCallback(
    async (source: TaskSourceName) => {
      setRefetching((current) => new Set(current).add(source));
      await act(source, () => api.refetchTaskSource(source));
      setRefetching((current) => {
        const next = new Set(current);
        next.delete(source);
        return next;
      });
    },
    [act],
  );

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
export function useTaskItems(source: TaskSourceName, revision: number) {
  const load = useCallback(() => api.listTaskItems(source), [source]);
  return useLoaded(source, load, revision);
}

export function useRedmineIssues(includeHidden: boolean, revision: number) {
  const load = useCallback(() => api.listRedmineIssues(includeHidden), [includeHidden]);
  return useLoaded(`${includeHidden}`, load, revision);
}

/** `issueId` missing: nothing is asked for. */
export function useRedmineIssue(issueId: number | undefined, revision: string) {
  const load = useCallback(
    () => (issueId === undefined ? Promise.resolve(undefined) : api.getRedmineIssue(issueId)),
    [issueId],
  );
  return useLoaded(`${issueId}`, load, revision);
}
