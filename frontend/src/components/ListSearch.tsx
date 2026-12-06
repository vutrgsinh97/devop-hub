import { useRef, type KeyboardEvent } from "react";
import { Search, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";

interface ListSearchProps {
  value: string;
  onChange: (value: string) => void;
}

/** Filters the source list as you type; Escape or the x button clears it. */
export function ListSearch({ value, onChange }: ListSearchProps) {
  const inputRef = useRef<HTMLInputElement>(null);

  function clearOnEscape(event: KeyboardEvent) {
    if (event.key !== "Escape") return;
    event.preventDefault();
    onChange("");
  }

  function clear() {
    onChange("");
    inputRef.current?.focus();
  }

  return (
    <div className="relative max-w-sm shrink-0">
      <Search className="pointer-events-none absolute top-2 left-2.5 size-4 text-muted-foreground" />
      {/* Not type="search": browsers would add a second x of their own. */}
      <Input
        ref={inputRef}
        className="px-8"
        placeholder="Search services"
        aria-label="Search services, sources and branches"
        value={value}
        onChange={(event) => onChange(event.target.value)}
        onKeyDown={clearOnEscape}
      />
      {value && (
        <Button
          variant="ghost"
          size="icon-xs"
          className="absolute top-1 right-1"
          aria-label="Clear search"
          onClick={clear}
        >
          <X />
        </Button>
      )}
    </div>
  );
}
