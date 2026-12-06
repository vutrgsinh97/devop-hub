import { useId, type FormEvent } from "react";
import { FolderBrowser } from "@/components/FolderBrowser";
import { FormError } from "@/components/FormError";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { normalizePath } from "@/sources";

export const relativePathError = "Enter an absolute folder path, for example /Users/me/code/app";

interface PathFieldProps {
  label: string;
  submitLabel: string;
  value: string;
  error: string | undefined;
  busy: boolean;
  /** Set while saving, so the results being saved cannot be thrown away. */
  disabled: boolean;
  placeholder: string;
  onChange: (value: string) => void;
  onSubmit: () => void;
  /** Several folders ticked in the folder browser. */
  onAddFolders: (folders: string[]) => void;
}

export function PathField({
  label,
  submitLabel,
  value,
  error,
  busy,
  disabled,
  placeholder,
  onChange,
  onSubmit,
  onAddFolders,
}: PathFieldProps) {
  const id = useId();
  const errorId = `${id}-error`;

  function submit(event: FormEvent) {
    event.preventDefault();
    onSubmit();
  }

  function select(folder: string) {
    // Picking the folder already typed must not throw away its scan results.
    if (folder !== normalizePath(value)) onChange(folder);
  }

  return (
    <form className="grid gap-1.5" onSubmit={submit} noValidate>
      <Label htmlFor={id}>{label}</Label>
      <div className="flex gap-2">
        <Input
          id={id}
          value={value}
          disabled={disabled}
          aria-invalid={Boolean(error)}
          aria-describedby={error ? errorId : undefined}
          placeholder={placeholder}
          onChange={(event) => onChange(event.target.value)}
        />
        <FolderBrowser
          path={value}
          disabled={disabled}
          onSelect={select}
          onAddFolders={onAddFolders}
        />
        <Button
          type="submit"
          variant="secondary"
          disabled={disabled || busy || value.trim() === ""}
        >
          {busy ? "Working…" : submitLabel}
        </Button>
      </div>
      <FormError id={errorId} message={error} />
    </form>
  );
}
