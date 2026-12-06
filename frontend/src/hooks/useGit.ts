import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "@/api/client";
import { gitKey } from "@/git";
import type { GitBranch, GitStatus, GitStatuses, GitTarget, Source } from "@/types";

interface UseGitOptions {
  workspaceId: string;
  sources: Source[];
  /** Called after an action changed a repository, so the branch shown comes from the service. */
  onChanged: () => void;
  /** An action of a row menu failed; the message is for a notice. */
  onFailed: (doing: string, error: unknown) => void;
}

const NO_STATUSES: GitStatuses = { sources: {}, services: {} };

/** Git status of one workspace's repositories, loaded on demand: no polling, no events. */
export function useGit({ workspaceId, sources, onChanged, onFailed }: UseGitOptions) {
  const [statuses, setStatuses] = useState<GitStatuses>(NO_STATUSES);
  /** Keys (see `gitKey`) of the repositories with an action running. */
  const [busy, setBusy] = useState<ReadonlySet<string>>(new Set());
  const [branches, setBranches] = useState<Record<string, GitBranch[]>>({});
  /** True once the first load has finished or failed; later loads leave it set. */
  const [loaded, setLoaded] = useState(false);
  const latestLoad = useRef(0);
  // Reload when sources or services come or go, not whenever the workspace is re-fetched.
  const itemIds = sources
    .map((source) => [source.id, ...source.services.map((service) => service.id)].join(","))
    .join(";");

  const load = useCallback(async () => {
    const id = (latestLoad.current += 1);
    try {
      const loaded = await api.getGitStatuses(workspaceId);
      if (id === latestLoad.current) setStatuses(loaded);
    } catch {
      // Marks are a convenience: the workspace load already reports an unreachable service.
    } finally {
      setLoaded(true);
    }
  }, [workspaceId]);

  useEffect(() => {
    void load();
    window.addEventListener("focus", load);
    return () => window.removeEventListener("focus", load);
  }, [load, itemIds]);

  /** Rejects with a message. Called when a menu or dialog opens, never per row on page load. */
  const loadBranches = useCallback(
    async (target: GitTarget) => {
      const loaded = await api.listBranches(workspaceId, target);
      setBranches((current) => ({ ...current, [gitKey(target)]: loaded }));
    },
    [workspaceId],
  );

  /** One action per repository at a time; rejects with the service's message. */
  const act = useCallback(
    async (target: GitTarget, run: () => Promise<GitStatus>) => {
      const key = gitKey(target);
      setBusy((current) => new Set(current).add(key));
      try {
        const status = await run();
        const group = target.kind === "source" ? "sources" : "services";
        setStatuses((current) => ({
          ...current,
          [group]: { ...current[group], [target.id]: status },
        }));
        onChanged();
      } finally {
        setBusy((current) => {
          const next = new Set(current);
          next.delete(key);
          return next;
        });
        // A refused or failed action may still have changed the repository.
        void load();
      }
    },
    [load, onChanged],
  );

  const runAction = useCallback(
    async (target: GitTarget, action: api.GitAction) => {
      if (busy.has(gitKey(target))) return;
      try {
        await act(target, () => api.runGitAction(workspaceId, target, action));
      } catch (error) {
        onFailed(`${action === "fetch" ? "Fetch" : "Pull"} failed for ${target.name}`, error);
      }
    },
    [act, busy, onFailed, workspaceId],
  );

  const checkout = useCallback(
    async (target: GitTarget, branch: string) => {
      // Same guard as fetch and pull; rejects so a dialog does not close as if it had worked.
      if (busy.has(gitKey(target))) {
        throw new Error("Another Git action is still running for this repository.");
      }
      await act(target, () => api.checkoutBranch(workspaceId, target, branch));
    },
    [act, busy, workspaceId],
  );

  return { statuses, loaded, busy, branches, loadBranches, runAction, checkout };
}
