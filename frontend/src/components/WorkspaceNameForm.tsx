import { useState, type FormEvent } from "react";
import { FormError } from "@/components/FormError";
import { useDialogLock } from "@/components/LockableDialog";
import { Button } from "@/components/ui/button";
import { DialogFooter } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useRequest } from "@/hooks/useRequest";

interface WorkspaceNameFormProps {
  initialName?: string;
  submitLabel: string;
  busyLabel: string;
  onCancel: () => void;
  /** Rejects with a message for the form. */
  onSubmit: (name: string) => Promise<void>;
}

export function WorkspaceNameForm({
  initialName = "",
  submitLabel,
  busyLabel,
  onCancel,
  onSubmit,
}: WorkspaceNameFormProps) {
  const [name, setName] = useState(initialName);
  const request = useRequest();
  useDialogLock(request.busy);
  const trimmed = name.trim();

  function submit(event: FormEvent) {
    event.preventDefault();
    if (trimmed && !request.busy) void request.run(() => onSubmit(trimmed), () => {});
  }

  return (
    <form className="grid gap-4" onSubmit={submit}>
      <div className="grid gap-1.5">
        <Label htmlFor="workspace-name">Name</Label>
        <Input
          id="workspace-name"
          value={name}
          placeholder="My workspace"
          onChange={(event) => setName(event.target.value)}
        />
      </div>
      <FormError message={request.error} />
      <DialogFooter>
        <Button type="button" variant="outline" disabled={request.busy} onClick={onCancel}>
          Cancel
        </Button>
        <Button type="submit" disabled={request.busy || trimmed === ""}>
          {request.busy ? busyLabel : submitLabel}
        </Button>
      </DialogFooter>
    </form>
  );
}
