import { useRef, useState } from "react";
import { Plus, Trash2 } from "lucide-react";
import { FormError } from "@/components/FormError";
import { useDialogLock } from "@/components/LockableDialog";
import { Button } from "@/components/ui/button";
import { DialogFooter } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { emptyEntry, isEnvKey, repeatedKeys, toEntries, toEnv } from "@/env";
import { useRequest } from "@/hooks/useRequest";
import type { EnvEntry, SharedEnvChange, Workspace } from "@/types";

type SharedEntry = EnvEntry & {
  secret: boolean;
  /** A secret that is already saved: its value is never sent to the page. */
  saved: boolean;
  /** A saved secret whose new value is being typed. */
  replacing: boolean;
};

const plain = { secret: false, saved: false, replacing: false };

function initialEntries(workspace: Workspace): SharedEntry[] {
  return [
    ...toEntries(workspace.sharedEnv).map((entry) => ({ ...entry, ...plain })),
    ...workspace.secretEnvKeys.map((key) => ({
      ...emptyEntry(),
      key,
      secret: true,
      saved: true,
      replacing: false,
    })),
  ];
}

function isBlank({ key, value, secret }: SharedEntry): boolean {
  return !secret && key.trim() === "" && value === "";
}

/** Whether the value will be written: a saved secret keeps its own unless replaced. */
function takesValue({ saved, replacing }: SharedEntry): boolean {
  return !saved || replacing;
}

function isValid(entry: SharedEntry): boolean {
  if (isBlank(entry) || entry.saved) return !entry.replacing || entry.value !== "";
  return isEnvKey(entry.key.trim()) && (!entry.secret || entry.value !== "");
}

interface SharedEnvFormProps {
  workspace: Workspace;
  onSave: (change: SharedEnvChange) => Promise<void>;
  onCancel: () => void;
  onDone: () => void;
}

export function SharedEnvForm({ workspace, onSave, onCancel, onDone }: SharedEnvFormProps) {
  const [entries, setEntries] = useState(() => initialEntries(workspace));
  // Secrets this form may remove: those it opened with and those it has since written, so
  // that a save that failed half-way can still be corrected.
  const known = useRef(new Set(workspace.secretEnvKeys));
  const request = useRequest();
  useDialogLock(request.busy);
  const repeated = repeatedKeys(entries);
  const canSave = repeated.size === 0 && entries.every(isValid);

  function change(next: SharedEntry[]) {
    request.reset();
    setEntries(next);
  }

  const patch = (id: number, patched: Partial<SharedEntry>) =>
    change(entries.map((entry) => (entry.id === id ? { ...entry, ...patched } : entry)));

  function save() {
    const secrets = entries.filter((entry) => entry.secret);
    const kept = new Set(secrets.map((entry) => entry.key.trim()));
    const written = Object.fromEntries(
      secrets.filter(takesValue).map((entry) => [entry.key.trim(), entry.value]),
    );
    const removed = [...known.current].filter((key) => !kept.has(key));
    Object.keys(written).forEach((key) => known.current.add(key));
    void request.run(
      () =>
        onSave({
          env: toEnv(entries.filter((entry) => !entry.secret)),
          secrets: written,
          removed,
        }),
      onDone,
    );
  }

  return (
    <div className="flex min-h-0 flex-col gap-4">
      {/* Nothing can change while a save runs: an edit would forget it and its error. */}
      <fieldset
        className="flex min-h-0 min-w-0 flex-col gap-2 overflow-auto p-0.5"
        disabled={request.busy}
      >
        {entries.length === 0 && (
          <p className="text-sm text-muted-foreground">No shared variables.</p>
        )}
        {entries.map((entry) => (
          <div key={entry.id} className="flex items-center gap-2">
            <Input
              className="flex-1 font-mono"
              aria-label="Variable name"
              placeholder="NAME"
              value={entry.key}
              readOnly={entry.saved}
              aria-invalid={repeated.has(entry.key.trim()) || (!isValid(entry) && !entry.saved)}
              onChange={(event) => patch(entry.id, { key: event.target.value })}
            />
            <div className="flex min-w-0 flex-1 items-center gap-2">
              {takesValue(entry) ? (
                <Input
                  className="font-mono"
                  type={entry.secret ? "password" : "text"}
                  autoComplete={entry.secret ? "new-password" : "off"}
                  aria-label={`Value of ${entry.key || "the variable"}`}
                  placeholder={entry.replacing ? "new value" : "value"}
                  value={entry.value}
                  onChange={(event) => patch(entry.id, { value: event.target.value })}
                />
              ) : (
                <span className="flex-1 text-sm text-muted-foreground">set</span>
              )}
              {entry.saved && (
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => patch(entry.id, { replacing: !entry.replacing, value: "" })}
                >
                  {entry.replacing ? "Keep" : "Replace"}
                </Button>
              )}
            </div>
            <label className="flex items-center gap-1.5 text-sm">
              <input
                type="checkbox"
                className="size-4 accent-primary"
                checked={entry.secret}
                // A saved value cannot be read back to become a plain one.
                disabled={entry.saved}
                onChange={(event) => patch(entry.id, { secret: event.target.checked })}
              />
              secret
            </label>
            <Button
              variant="ghost"
              size="icon-sm"
              aria-label={`Remove variable ${entry.key}`}
              onClick={() => change(entries.filter((item) => item.id !== entry.id))}
            >
              <Trash2 />
            </Button>
          </div>
        ))}
        {repeated.size > 0 && (
          <p className="text-sm text-destructive">Each name can be used only once.</p>
        )}
        <Button
          variant="outline"
          size="sm"
          className="w-fit"
          onClick={() => change([...entries, { ...emptyEntry(), ...plain }])}
        >
          <Plus />
          Add variable
        </Button>
      </fieldset>
      <FormError message={request.error} />
      <DialogFooter>
        <Button variant="outline" disabled={request.busy} onClick={onCancel}>
          Cancel
        </Button>
        <Button disabled={request.busy || !canSave} onClick={save}>
          {request.busy ? "Saving…" : "Save"}
        </Button>
      </DialogFooter>
    </div>
  );
}
