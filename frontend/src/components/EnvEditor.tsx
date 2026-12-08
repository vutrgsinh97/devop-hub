import { Plus, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { emptyEntry, isEnvKey, repeatedKeys } from "@/env";
import type { EnvEntry } from "@/types";

interface EnvEditorProps {
  entries: EnvEntry[];
  onChange: (entries: EnvEntry[]) => void;
}

/** The environment variables of one service, as name and value rows. */
export function EnvEditor({ entries, onChange }: EnvEditorProps) {
  const repeated = repeatedKeys(entries);
  const patch = (id: number, change: Partial<EnvEntry>) =>
    onChange(entries.map((entry) => (entry.id === id ? { ...entry, ...change } : entry)));
  const invalid = ({ key, value }: EnvEntry) =>
    repeated.has(key.trim()) || (key.trim() === "" ? value !== "" : !isEnvKey(key.trim()));

  return (
    <fieldset className="grid min-w-0 gap-2">
      <legend className="mb-1.5 text-sm font-medium">Environment</legend>
      {entries.map((entry) => (
        <div key={entry.id} className="flex items-center gap-2">
          <Input
            className="flex-1 font-mono"
            aria-label="Variable name"
            placeholder="NAME"
            value={entry.key}
            aria-invalid={invalid(entry)}
            onChange={(event) => patch(entry.id, { key: event.target.value })}
          />
          <Input
            className="flex-1 font-mono"
            aria-label={`Value of ${entry.key || "the variable"}`}
            placeholder="value"
            value={entry.value}
            onChange={(event) => patch(entry.id, { value: event.target.value })}
          />
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={`Remove variable ${entry.key}`}
            onClick={() => onChange(entries.filter((item) => item.id !== entry.id))}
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
        onClick={() => onChange([...entries, emptyEntry()])}
      >
        <Plus />
        Add variable
      </Button>
    </fieldset>
  );
}
