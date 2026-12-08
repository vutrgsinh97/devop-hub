import { useId } from "react";
import { Trash2 } from "lucide-react";
import { EnvEditor } from "@/components/EnvEditor";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import type { ServiceDraft } from "@/types";

/** The fields typed as one line of text. */
type Field = Exclude<keyof ServiceDraft, "env">;

const fields: { key: Field; label: string }[] = [
  { key: "name", label: "Name" },
  { key: "cwd", label: "Folder (cwd)" },
  { key: "run", label: "Run command" },
  { key: "build", label: "Build command" },
];

const required: Field[] = ["name", "run"];

interface SuggestionRowProps {
  draft: ServiceDraft;
  onChange: (patch: Partial<ServiceDraft>) => void;
  /** Without it the row cannot be removed. */
  onRemove?: () => void;
  /** Set together with `onTick` for a row that can be left out of saving. */
  ticked?: boolean;
  onTick?: (ticked: boolean) => void;
}

export function SuggestionRow({
  draft,
  onChange,
  onRemove,
  ticked = true,
  onTick,
}: SuggestionRowProps) {
  const idPrefix = useId();
  const name = draft.name || "service";

  return (
    <div className="flex items-start gap-2 rounded-lg border p-3">
      {onTick && (
        <input
          type="checkbox"
          className="mt-0.5 size-4 shrink-0 accent-primary"
          aria-label={`Add ${name}`}
          checked={ticked}
          onChange={(event) => onTick(event.target.checked)}
        />
      )}
      <div className="grid min-w-0 flex-1 gap-3 sm:grid-cols-2">
        {fields.map(({ key, label }) => (
          <div key={key} className="grid gap-1.5">
            <Label htmlFor={`${idPrefix}-${key}`}>{label}</Label>
            <Input
              id={`${idPrefix}-${key}`}
              value={draft[key]}
              aria-invalid={ticked && required.includes(key) && draft[key].trim() === ""}
              onChange={(event) => onChange({ [key]: event.target.value })}
            />
          </div>
        ))}
        <div className="min-w-0 sm:col-span-2">
          <EnvEditor entries={draft.env} onChange={(env) => onChange({ env })} />
        </div>
      </div>
      {onRemove && (
        <Button variant="ghost" size="icon-sm" aria-label={`Remove ${name}`} onClick={onRemove}>
          <Trash2 />
        </Button>
      )}
    </div>
  );
}
