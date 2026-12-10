import type { TaskSourceName } from "@/types";

// Pages are switched by local state; there is no router.
export type Page =
  | { kind: "overview" }
  /** `issue`: address of a Redmine issue whose drawer opens. */
  | { kind: "tasks"; tab?: TaskSourceName; issue?: string }
  | { kind: "workspaces" }
  | { kind: "workspace"; workspaceId: string; focus?: Focus }
  | { kind: "logs" }
  | { kind: "worktrees" }
  /** `jobId`: the job to bring into view. */
  | { kind: "queue"; jobId?: string }
  | { kind: "settings" };

/** What the workspace page should open and select, e.g. after a search. */
export interface Focus {
  sourceId: string;
  serviceId?: string;
}

export type Navigate = (page: Page) => void;

/** A change to something saved, made in a dialog. */
export type ManageRequest =
  | { kind: "renameWorkspace" | "removeWorkspace" | "sharedEnv"; workspaceId: string }
  | { kind: "sourceSettings" | "removeSource"; workspaceId: string; sourceId: string }
  | {
      kind: "editService" | "removeService";
      workspaceId: string;
      sourceId: string;
      serviceId: string;
    };
