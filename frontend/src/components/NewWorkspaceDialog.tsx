import { LockableDialog } from "@/components/LockableDialog";
import { DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { WorkspaceNameForm } from "@/components/WorkspaceNameForm";

interface NewWorkspaceDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** Rejects with a message for the form. */
  onCreate: (name: string) => Promise<void>;
}

export function NewWorkspaceDialog({ open, onOpenChange, onCreate }: NewWorkspaceDialogProps) {
  return (
    <LockableDialog open={open} onClose={() => onOpenChange(false)}>
      <DialogHeader>
        <DialogTitle>New workspace</DialogTitle>
        <DialogDescription>Name it now, add source folders next.</DialogDescription>
      </DialogHeader>
      {/* Mounted only while open, so every opening starts with an empty form. */}
      <WorkspaceNameForm
        submitLabel="Create"
        busyLabel="Creating…"
        onCancel={() => onOpenChange(false)}
        onSubmit={async (name) => {
          await onCreate(name);
          onOpenChange(false);
        }}
      />
    </LockableDialog>
  );
}
