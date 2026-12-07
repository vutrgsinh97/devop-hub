import { useEffect, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { Search } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { cn } from "@/lib/utils";
import type { Page } from "@/navigation";
import type { Workspace } from "@/types";

interface Result {
  key: string;
  kind: "Workspace" | "Source" | "Service";
  name: string;
  context: string;
  /** Lower-case text the query is matched against. */
  text: string;
  page: Page;
}

function searchIndex(workspaces: Workspace[]): Result[] {
  const results: Result[] = [];
  const add = (result: Omit<Result, "text">, ...matched: string[]) =>
    results.push({ ...result, text: matched.join(" ").toLowerCase() });

  for (const workspace of workspaces) {
    const workspaceId = workspace.id;
    add(
      {
        key: workspaceId,
        kind: "Workspace",
        name: workspace.name,
        context: "",
        page: { kind: "workspace", workspaceId },
      },
      workspace.name,
    );
    for (const source of workspace.sources) {
      add(
        {
          key: source.id,
          kind: "Source",
          name: source.name,
          context: workspace.name,
          page: { kind: "workspace", workspaceId, focus: { sourceId: source.id } },
        },
        source.name,
        source.path,
      );
      for (const service of source.services) {
        // The source entry already leads to a lone service of the same name.
        if (source.services.length === 1 && service.name === source.name) continue;
        add(
          {
            key: service.id,
            kind: "Service",
            name: service.name,
            context: `${workspace.name} / ${source.name}`,
            page: {
              kind: "workspace",
              workspaceId,
              focus: { sourceId: source.id, serviceId: service.id },
            },
          },
          service.name,
        );
      }
    }
  }
  return results;
}

interface HubSearchProps {
  workspaces: Workspace[];
  onSelect: (page: Page) => void;
}

const isMac = /Mac|iPhone|iPad/.test(navigator.userAgent);

function isEditable(target: EventTarget | null) {
  if (!(target instanceof HTMLElement)) return false;
  return target.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName);
}

export function HubSearch({ workspaces, onSelect }: HubSearchProps) {
  const [query, setQuery] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);
  const needle = query.trim().toLowerCase();
  const matches = needle
    ? searchIndex(workspaces).filter((result) => result.text.includes(needle))
    : [];

  useEffect(() => {
    // ⌘K / Ctrl+K works everywhere; "/" only outside text fields.
    function focusOnShortcut(event: globalThis.KeyboardEvent) {
      const isCommandK =
        (event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "k";
      const isSlash =
        event.key === "/" &&
        !event.metaKey &&
        !event.ctrlKey &&
        !event.altKey &&
        !isEditable(event.target);
      if (!isCommandK && !isSlash) return;
      event.preventDefault();
      inputRef.current?.focus();
      inputRef.current?.select();
    }
    document.addEventListener("keydown", focusOnShortcut);
    return () => document.removeEventListener("keydown", focusOnShortcut);
  }, []);

  function select(page: Page) {
    setQuery("");
    onSelect(page);
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    if (matches[0]) select(matches[0].page);
  }

  function closeOnEscape(event: KeyboardEvent) {
    if (event.key !== "Escape") return;
    setQuery("");
    inputRef.current?.blur();
  }

  return (
    // Narrowest next to the sidebar on a small window, so the page name stays readable.
    <form
      role="search"
      className="relative w-40 md:w-32 lg:w-64"
      onSubmit={submit}
      onKeyDown={closeOnEscape}
    >
      <Search className="pointer-events-none absolute top-2 left-2.5 size-4 text-muted-foreground" />
      <Input
        ref={inputRef}
        type="search"
        className="pl-8"
        placeholder="Search"
        aria-label="Search workspaces, sources and services"
        value={query}
        onChange={(event) => setQuery(event.target.value)}
      />
      {!query && (
        <kbd
          aria-hidden="true"
          className={cn(
            "pointer-events-none absolute top-1.5 right-2 rounded border bg-muted px-1 font-mono text-xs text-muted-foreground",
            // The longer hint would cover the placeholder of the narrowest box.
            !isMac && "md:max-lg:hidden",
          )}
        >
          {isMac ? "⌘K" : "Ctrl K"}
        </kbd>
      )}
      {needle && (
        <div className="absolute top-full right-0 z-20 mt-1 grid max-h-80 w-80 gap-0.5 overflow-auto rounded-lg border bg-popover p-1 text-popover-foreground shadow-md">
          {matches.length === 0 && (
            <p className="px-2 py-1.5 text-sm text-muted-foreground">No match</p>
          )}
          {matches.map((result) => (
            <Button
              key={result.key}
              type="button"
              variant="ghost"
              className="h-auto justify-between gap-3 py-1.5 text-left"
              onClick={() => select(result.page)}
            >
              <span className="grid min-w-0">
                <span className="truncate">{result.name}</span>
                {result.context && (
                  <span className="truncate text-xs text-muted-foreground">{result.context}</span>
                )}
              </span>
              <span className="text-xs text-muted-foreground">{result.kind}</span>
            </Button>
          ))}
        </div>
      )}
    </form>
  );
}
