import { useState, type ReactNode } from "react";
import { FormError } from "@/components/FormError";
import { LockableDialog, useDialogLock } from "@/components/LockableDialog";
import { canSaveRows, savedRows, type Row } from "@/components/serviceRows";
import { SharedEnvForm } from "@/components/SharedEnvForm";
import { SuggestionList } from "@/components/SuggestionList";
import { SuggestionRow } from "@/components/SuggestionRow";
import { Button } from "@/components/ui/button";
import { DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { WorkspaceNameForm } from "@/components/WorkspaceNameForm";
import { useRequest } from "@/hooks/useRequest";
import type { ManageRequest } from "@/navigation";
import type { EditedService, SharedEnvChange, Source, Workspace } from "@/types";

export interface ManageActions {
  /** All of these reject with a message for the dialog. */
  renameWorkspace: (workspaceId: string, name: string) => Promise<void>;
  removeWorkspace: (workspaceId: string) => Promise<void>;
  updateServices: (workspaceId: string, source: Source, services: EditedService[]) => Promise<void>;
  removeSource: (workspaceId: string, sourceId: string) => Promise<void>;
  saveSharedEnv: (workspaceId: string, change: SharedEnvChange) => Promise<void>;
}

interface ManageDialogProps {
  /** What to change; the dialog is open while it points at something that exists. */
  request: ManageRequest | undefined;
  workspaces: Workspace[];
  actions: ManageActions;
  onClose: () => void;
}

export function ManageDialog({ request, workspaces, actions, onClose }: ManageDialogProps) {
  const workspace = workspaces.find((item) => item.id === request?.workspaceId);
  const source =
    request && "sourceId" in request
      ? workspace?.sources.find((item) => item.id === request.sourceId)
      : undefined;
  const service =
    request && "serviceId" in request
      ? source?.services.find((item) => item.id === request.serviceId)
      : undefined;

  function content() {
    if (!request || !workspace) return null;

    if (request.kind === "renameWorkspace") {
      return (
        <>
          <Header title="Rename workspace" description={`Currently “${workspace.name}”.`} />
          <WorkspaceNameForm
            initialName={workspace.name}
            submitLabel="Rename"
            busyLabel="Renaming…"
            onCancel={onClose}
            onSubmit={async (name) => {
              await actions.renameWorkspace(workspace.id, name);
              onClose();
            }}
          />
        </>
      );
    }
    if (request.kind === "sharedEnv") {
      return (
        <>
          <Header
            title={`Shared env — ${workspace.name}`}
            description="Passed to every service of the workspace from the next run or build; a service's own env wins. Secret values are kept in the macOS Keychain and are not shown again."
          />
          <SharedEnvForm
            key={workspace.id}
            workspace={workspace}
            onCancel={onClose}
            onSave={(change) => actions.saveSharedEnv(workspace.id, change)}
            onDone={onClose}
          />
        </>
      );
    }
    if (request.kind === "removeWorkspace") {
      return (
        <>
          <Header
            title={`Remove workspace “${workspace.name}”?`}
            description={
              <>
                The workspace and its sources are removed from devops-hub. No folder or file is
                deleted.
                {workspace.secretEnvKeys.length > 0 &&
                  " Its shared secrets are also deleted from the Keychain."}
              </>
            }
          />
          <ConfirmRemove
            label="Remove workspace"
            onCancel={onClose}
            onConfirm={() => actions.removeWorkspace(workspace.id)}
            onDone={onClose}
          />
        </>
      );
    }

    if (!source) return null;

    if (request.kind === "removeSource") {
      return (
        <>
          <Header
            title={`Remove source “${source.name}”?`}
            description={
              <>
                <span className="break-all">{source.path}</span> and its services are removed from
                devops-hub. No folder or file is deleted.
              </>
            }
          />
          <ConfirmRemove
            label="Remove source"
            onCancel={onClose}
            onConfirm={() => actions.removeSource(workspace.id, source.id)}
            onDone={onClose}
          />
        </>
      );
    }
    const save = (rows: Row[]) => actions.updateServices(workspace.id, source, rows);

    if (request.kind === "sourceSettings") {
      return (
        <>
          <Header
            title={`Source settings — ${source.name}`}
            description="Changes apply from the next run."
          />
          <ServicesForm
            sourcePath={source.path}
            initialRows={savedRows(source)}
            onCancel={onClose}
            onSave={save}
            onDone={onClose}
          />
        </>
      );
    }

    if (!service) return null;
    const rows = savedRows(source);
    const isTarget = (row: Row) => row.saved?.id === service.id;

    if (request.kind === "removeService") {
      return (
        <>
          <Header
            title={`Remove service “${service.name}”?`}
            description={
              <>
                It is removed from source {source.name}. No folder or file is deleted.
                {source.services.length === 1 &&
                  " It is the only service: the source stays, without services."}
              </>
            }
          />
          <ConfirmRemove
            label="Remove service"
            onCancel={onClose}
            onConfirm={() => save(rows.filter((row) => !isTarget(row)))}
            onDone={onClose}
          />
        </>
      );
    }
    return (
      <>
        <Header
          title={`Edit service “${service.name}”`}
          description="Changes apply from the next run."
        />
        <ServicesForm
          single
          sourcePath={source.path}
          initialRows={rows.filter(isTarget)}
          onCancel={onClose}
          onSave={([edited]) => save(rows.map((row) => (isTarget(row) ? edited : row)))}
          onDone={onClose}
        />
      </>
    );
  }

  const shown = content();

  return (
    <LockableDialog
      open={shown !== null}
      onClose={onClose}
      className={
        request?.kind === "sourceSettings" ||
        request?.kind === "editService" ||
        request?.kind === "sharedEnv"
          ? "max-h-[85svh] grid-rows-[auto_minmax(0,1fr)] sm:max-w-2xl"
          : "sm:max-w-md"
      }
    >
      {shown}
    </LockableDialog>
  );
}

function Header({ title, description }: { title: string; description: ReactNode }) {
  return (
    <DialogHeader>
      <DialogTitle className="break-all">{title}</DialogTitle>
      <DialogDescription className="break-words">{description}</DialogDescription>
    </DialogHeader>
  );
}

interface ConfirmRemoveProps {
  label: string;
  onCancel: () => void;
  onConfirm: () => Promise<void>;
  onDone: () => void;
}

export function ConfirmRemove({ label, onCancel, onConfirm, onDone }: ConfirmRemoveProps) {
  const request = useRequest();
  useDialogLock(request.busy);

  return (
    <div className="grid gap-4">
      <FormError message={request.error} />
      <DialogFooter>
        <Button variant="outline" disabled={request.busy} onClick={onCancel}>
          Cancel
        </Button>
        <Button
          variant="destructive"
          disabled={request.busy}
          onClick={() => void request.run(onConfirm, onDone)}
        >
          {request.busy ? "Removing…" : label}
        </Button>
      </DialogFooter>
    </div>
  );
}

interface ServicesFormProps {
  sourcePath: string;
  initialRows: Row[];
  /** Edits one service: no rows can be added or removed. */
  single?: boolean;
  onCancel: () => void;
  onSave: (rows: Row[]) => Promise<void>;
  onDone: () => void;
}

function ServicesForm({
  sourcePath,
  initialRows,
  single = false,
  onCancel,
  onSave,
  onDone,
}: ServicesFormProps) {
  const [rows, setRows] = useState(initialRows);
  const request = useRequest();
  useDialogLock(request.busy);

  function change(next: Row[]) {
    request.reset();
    setRows(next);
  }

  return (
    <div className="flex min-h-0 flex-col gap-4">
      <div className="flex min-h-0 flex-col gap-3 overflow-auto">
        <div className="grid gap-1">
          <span className="text-muted-foreground">Source folder</span>
          <span className="font-mono text-xs break-all">{sourcePath}</span>
        </div>
        {single ? (
          <SuggestionRow
            draft={rows[0]}
            onChange={(patch) => change([{ ...rows[0], ...patch }])}
          />
        ) : (
          <SuggestionList
            rows={rows}
            emptyMessage="No services. Saving needs at least one."
            onChange={change}
          />
        )}
      </div>
      <FormError message={request.error} />
      <DialogFooter>
        <Button variant="outline" disabled={request.busy} onClick={onCancel}>
          Cancel
        </Button>
        <Button
          disabled={request.busy || !canSaveRows(rows)}
          onClick={() => void request.run(() => onSave(rows), onDone)}
        >
          {request.busy ? "Saving…" : "Save"}
        </Button>
      </DialogFooter>
    </div>
  );
}
