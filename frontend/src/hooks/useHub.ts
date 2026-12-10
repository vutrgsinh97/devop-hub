import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "@/api/client";
import type { Runtimes } from "@/metrics";
import type {
  EditedService,
  Job,
  LogLine,
  ProcessNotification,
  Service,
  ServiceAction,
  ServiceLog,
  ServiceInfo,
  ServiceRuntime,
  SharedEnvChange,
  Source,
  SourceDraft,
  Workspace,
} from "@/types";

const FIRST_RETRY_MS = 1000;
const MAX_RETRY_MS = 10000;
const MAX_LOG_LINES = 1000;
const MAX_NOTICES = 5;

export type Connection = "connecting" | "online" | "offline";

/** Something that went wrong with a request or an accepted action. */
export interface Notice {
  id: number;
  serviceId?: string;
  action?: ServiceAction;
  message: string;
}

let lastLineId = 0;
let lastNoticeId = 0;

function toLines(texts: string[]): LogLine[] {
  return texts.map((text) => ({ id: (lastLineId += 1), text }));
}

interface LogEvent {
  serviceId: string;
  lines: string[];
}

interface StatusEvent {
  serviceId: string;
  runtime: ServiceRuntime;
}

interface ActionErrorEvent {
  serviceId: string;
  action: string;
  message: string;
}

/** `onConnect`, `onNotification` and `onJob` must stay the same, or the stream is opened again. */
export function useHub(
  onConnect: () => void,
  onNotification: (notification: ProcessNotification) => void,
  onJob: (job: Job) => void,
) {
  /** Undefined until the first successful load. */
  const [workspaces, setWorkspaces] = useState<Workspace[]>();
  const [runtimes, setRuntimes] = useState<Runtimes>({});
  const [connection, setConnection] = useState<Connection>("connecting");
  const [logServiceId, watchLog] = useState<string>();
  const [log, setLog] = useState<ServiceLog>();
  const [notices, setNotices] = useState<Notice[]>([]);
  const [info, setInfo] = useState<ServiceInfo>();
  // Raised when a job may have changed, for the Queue page to read the jobs again.
  const [jobsRevision, setJobsRevision] = useState(0);
  // Raised to replace a stream that may be dead without having reported it.
  const [streamEpoch, setStreamEpoch] = useState(0);
  const latestLoad = useRef(0);

  const notify = useCallback((notice: Omit<Notice, "id">) => {
    const added = { ...notice, id: (lastNoticeId += 1) };
    setNotices((current) => [...current, added].slice(-MAX_NOTICES));
  }, []);

  const dismiss = useCallback((id: number) => {
    setNotices((current) => current.filter((notice) => notice.id !== id));
  }, []);

  const goOffline = useCallback(() => {
    setConnection("offline");
    setStreamEpoch((epoch) => epoch + 1);
  }, []);

  /** Resolves to false if the background service did not answer. */
  const refresh = useCallback(async (): Promise<boolean> => {
    const load = (latestLoad.current += 1);
    try {
      const loaded = await api.listWorkspaces();
      if (load !== latestLoad.current) return true;
      setWorkspaces(loaded);
      setConnection("online");
      return true;
    } catch (error) {
      if (load !== latestLoad.current) return true;
      if (error instanceof api.UnreachableError) {
        setConnection("offline");
        return false;
      }
      notify({ message: api.errorMessage(error) });
      return true;
    }
  }, [notify]);

  useEffect(() => {
    let stream: EventSource;
    let retry: number | undefined;
    let delay = FIRST_RETRY_MS;

    function on<T>(name: string, handle: (data: T) => void) {
      stream.addEventListener(name, (event) =>
        handle(JSON.parse((event as MessageEvent).data) as T),
      );
    }

    const jobsChanged = () => setJobsRevision((revision) => revision + 1);

    function open() {
      stream = new EventSource(api.eventsUrl(logServiceId));
      on<{ runtimes: Runtimes }>("snapshot", (data) => {
        delay = FIRST_RETRY_MS;
        setRuntimes(data.runtimes);
        // Workspaces may have changed while there was no stream.
        void refresh();
        jobsChanged();
        onConnect();
      });
      on<ProcessNotification>("notification", onNotification);
      on<Job>("job", (job) => {
        jobsChanged();
        onJob(job);
      });
      const setRuntime = ({ serviceId, runtime }: StatusEvent) =>
        setRuntimes((current) => ({ ...current, [serviceId]: runtime }));
      on<StatusEvent>("status", setRuntime);
      on<StatusEvent>("metrics", setRuntime);
      on<LogEvent>("logTail", ({ serviceId, lines }) =>
        setLog({ serviceId, lines: toLines(lines).slice(-MAX_LOG_LINES) }),
      );
      on<LogEvent>("log", ({ serviceId, lines }) => {
        const added = toLines(lines);
        setLog((current) =>
          current?.serviceId === serviceId
            ? { serviceId, lines: [...current.lines, ...added].slice(-MAX_LOG_LINES) }
            : current,
        );
      });
      on<ActionErrorEvent>("actionError", ({ serviceId, action, message }) =>
        notify({ serviceId, action: api.actionFromPath(action), message }),
      );
      // EventSource gives up after an HTTP error (the dev proxy answers one while the
      // service is down), so reconnecting is done here.
      stream.onerror = () => {
        stream.close();
        retry = window.setTimeout(open, delay);
        delay = Math.min(delay * 2, MAX_RETRY_MS);
        // Tells a service that is down from a stream it refused, e.g. for a removed service.
        void refresh();
      };
    }

    open();
    return () => {
      stream.close();
      window.clearTimeout(retry);
    };
  }, [logServiceId, streamEpoch, notify, refresh, onConnect, onNotification, onJob]);

  // There is no event for workspace changes made in another tab.
  useEffect(() => {
    async function reload() {
      if (!(await refresh())) goOffline();
    }
    window.addEventListener("focus", reload);
    return () => window.removeEventListener("focus", reload);
  }, [goOffline, refresh]);

  const fail = useCallback(
    (error: unknown, context: Omit<Notice, "id" | "message"> = {}) => {
      if (error instanceof api.UnreachableError) goOffline();
      notify({ ...context, message: api.errorMessage(error) });
    },
    [goOffline, notify],
  );

  /** Like `fail`, with the message led by what was being done. */
  const failDoing = useCallback(
    (doing: string, error: unknown) => {
      if (error instanceof api.UnreachableError) goOffline();
      notify({ message: `${doing}: ${api.errorMessage(error)}` });
    },
    [goOffline, notify],
  );

  // The port and data folder are not known to the page; loaded whenever the service answers.
  useEffect(() => {
    if (connection !== "online") return;
    api
      .getInfo()
      .then(setInfo)
      // The sidebar and Settings fall back to what the page knows.
      .catch(() => {});
  }, [connection]);

  const runAction = useCallback(
    async (service: Service, action: ServiceAction) => {
      try {
        await api.runServiceAction(service.id, action);
      } catch (error) {
        fail(error, { serviceId: service.id, action });
      }
    },
    [fail],
  );

  const stopWorkspace = useCallback(
    async (workspace: Workspace) => {
      try {
        const { refused } = await api.stopWorkspace(workspace.id);
        for (const { serviceId, message } of refused) {
          notify({ serviceId, action: "stop", message });
        }
      } catch (error) {
        fail(error);
      }
    },
    [fail, notify],
  );

  /** Throws with a message for the form. */
  const addWorkspace = useCallback(
    async (name: string): Promise<Workspace> => {
      const added = await api.createWorkspace(name);
      setWorkspaces((current) => [...(current ?? []), added]);
      // Also discards a load that started before the workspace existed.
      void refresh();
      return added;
    },
    [refresh],
  );

  /** Shows a saved change at once and then loads what the service has. */
  const applyChange = useCallback(
    (change: (current: Workspace[]) => Workspace[]) => {
      setWorkspaces((current) => current && change(current));
      void refresh();
    },
    [refresh],
  );

  const changeWorkspace = useCallback(
    (workspaceId: string, change: (workspace: Workspace) => Workspace) =>
      applyChange((current) =>
        current.map((workspace) => (workspace.id === workspaceId ? change(workspace) : workspace)),
      ),
    [applyChange],
  );

  // The changes below throw with a message for their form or dialog.

  const addSource = useCallback(
    async (workspaceId: string, draft: SourceDraft): Promise<Source> => {
      const added = await api.addSource(workspaceId, draft);
      changeWorkspace(workspaceId, (workspace) => ({
        ...workspace,
        sources: [...workspace.sources, added],
      }));
      return added;
    },
    [changeWorkspace],
  );

  const renameWorkspace = useCallback(
    async (workspaceId: string, name: string) => {
      const renamed = await api.renameWorkspace(workspaceId, name);
      changeWorkspace(workspaceId, () => renamed);
    },
    [changeWorkspace],
  );

  const removeWorkspace = useCallback(
    async (workspaceId: string) => {
      await api.removeWorkspace(workspaceId);
      applyChange((current) => current.filter((workspace) => workspace.id !== workspaceId));
    },
    [applyChange],
  );

  const updateServices = useCallback(
    async (workspaceId: string, source: Source, services: EditedService[]) => {
      const saved = await api.updateServices(workspaceId, source, services);
      changeWorkspace(workspaceId, (workspace) => ({
        ...workspace,
        sources: workspace.sources.map((item) => (item.id === saved.id ? saved : item)),
      }));
    },
    [changeWorkspace],
  );

  /** Removals first, so that a name can move between plain values and secrets. */
  const saveSharedEnv = useCallback(
    async (workspaceId: string, { env, secrets, removed }: SharedEnvChange) => {
      try {
        for (const key of removed) await api.removeSecret(workspaceId, key);
        await api.saveSharedEnv(workspaceId, env);
        for (const [key, value] of Object.entries(secrets)) {
          await api.saveSecret(workspaceId, key, value);
        }
      } finally {
        // Also after a failure: part of the change may have been saved.
        await refresh();
      }
    },
    [refresh],
  );

  const removeSource = useCallback(
    async (workspaceId: string, sourceId: string) => {
      await api.removeSource(workspaceId, sourceId);
      changeWorkspace(workspaceId, (workspace) => ({
        ...workspace,
        sources: workspace.sources.filter((source) => source.id !== sourceId),
      }));
    },
    [changeWorkspace],
  );

  return {
    renameWorkspace,
    removeWorkspace,
    updateServices,
    removeSource,
    saveSharedEnv,
    workspaces,
    runtimes,
    jobsRevision,
    connection,
    info,
    refresh,
    failDoing,
    log,
    watchLog,
    notices,
    dismiss,
    runAction,
    stopWorkspace,
    addWorkspace,
    addSource,
  };
}
