import { useState } from "react";
import { LockableDialog, useDialogLock } from "@/components/LockableDialog";
import { OneFolderForm } from "@/components/OneFolderForm";
import { ParentFolderForm } from "@/components/ParentFolderForm";
import { PickedFolders } from "@/components/PickedFolders";
import { Button } from "@/components/ui/button";
import { DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { useSaveSources } from "@/hooks/useSaveSources";
import type { Source, SourceDraft, Workspace } from "@/types";

interface AddSourceDialogProps {
  /** The workspace being added to; the dialog is open while there is one. */
  workspace: Workspace | undefined;
  workspaces: Workspace[];
  onClose: () => void;
  onAddSource: (workspaceId: string, draft: SourceDraft) => Promise<Source>;
  onSaved: (workspaceId: string, added: Source[]) => void;
}

export function AddSourceDialog({
  workspace,
  workspaces,
  onClose,
  onAddSource,
  onSaved,
}: AddSourceDialogProps) {
  return (
    <LockableDialog
      open={workspace !== undefined}
      onClose={onClose}
      className="max-h-[85svh] grid-rows-[auto_minmax(0,1fr)] sm:max-w-2xl"
    >
      <DialogHeader>
        <DialogTitle className="break-all">
          Add source{workspace ? ` to ${workspace.name}` : ""}
        </DialogTitle>
        <DialogDescription>
          Scan folders, then review the suggested services. Nothing is run.
        </DialogDescription>
      </DialogHeader>
      {/* Mounted only while open, so every opening starts with an empty form. */}
      {workspace && (
        <AddSourceForms
          workspaces={workspaces}
          onCancel={onClose}
          onAddSource={(draft) => onAddSource(workspace.id, draft)}
          onSaved={(added) => {
            onSaved(workspace.id, added);
            onClose();
          }}
        />
      )}
    </LockableDialog>
  );
}

const modes = [
  { id: "folder", label: "One folder" },
  { id: "parent", label: "Parent folder" },
] as const;

interface AddSourceFormsProps {
  workspaces: Workspace[];
  onCancel: () => void;
  onAddSource: (draft: SourceDraft) => Promise<Source>;
  onSaved: (added: Source[]) => void;
}

function AddSourceForms({ workspaces, onCancel, onAddSource, onSaved }: AddSourceFormsProps) {
  const [mode, setMode] = useState<(typeof modes)[number]["id"]>("folder");
  const saving = useSaveSources(onAddSource, onSaved);
  useDialogLock(saving.busy);
  const Form = mode === "folder" ? OneFolderForm : ParentFolderForm;
  // Folders ticked in the folder browser; their review takes the place of the form.
  const [picked, setPicked] = useState<string[]>();

  function closeReview() {
    saving.reset();
    setPicked(undefined);
  }

  return (
    <div className="flex min-h-0 flex-col gap-4">
      <div role="group" aria-label="What to add" className="flex w-fit gap-1 rounded-lg bg-muted p-1">
        {modes.map(({ id, label }) => (
          <Button
            key={id}
            size="sm"
            variant={mode === id ? "outline" : "ghost"}
            aria-pressed={mode === id}
            disabled={saving.busy}
            onClick={() => {
              closeReview();
              setMode(id);
            }}
          >
            {label}
          </Button>
        ))}
      </div>
      {/* Hidden rather than removed, so "Back" returns to the form as it was. */}
      <div className={picked ? "hidden" : "contents"}>
        <Form
          workspaces={workspaces}
          onCancel={onCancel}
          saving={saving}
          onAddFolders={(folders) => {
            saving.reset();
            setPicked(folders);
          }}
        />
      </div>
      {picked && (
        <PickedFolders
          folders={picked}
          workspaces={workspaces}
          saving={saving}
          onCancel={onCancel}
          onBack={closeReview}
        />
      )}
    </div>
  );
}
