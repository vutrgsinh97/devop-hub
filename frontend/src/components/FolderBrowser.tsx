import { Fragment, useEffect, useState } from "react";
import { ArrowUp, Folder, FolderOpen } from "lucide-react";
import { ApiError, listDirs, type DirListing } from "@/api/client";
import { FormError } from "@/components/FormError";
import { Badge } from "@/components/ui/badge";
import {
  Breadcrumb,
  BreadcrumbItem,
  BreadcrumbLink,
  BreadcrumbList,
  BreadcrumbPage,
  BreadcrumbSeparator,
} from "@/components/ui/breadcrumb";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { useRequest } from "@/hooks/useRequest";
import { folderName, normalizePath, plural } from "@/sources";

interface FolderBrowserProps {
  /** The text of the button that opens the dialog. */
  label?: string;
  /** The typed path; browsing starts there if it is a known folder. */
  path: string;
  disabled: boolean;
  onSelect: (path: string) => void;
  /** Ticked folders, each to be added as its own source. */
  onAddFolders: (folders: string[]) => void;
}

/** A button and the dialog it opens to pick one or several folders. */
export function FolderBrowser({
  label = "Browse…",
  path,
  disabled,
  onSelect,
  onAddFolders,
}: FolderBrowserProps) {
  const [open, setOpen] = useState(false);

  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger asChild>
        <Button type="button" variant="outline" disabled={disabled}>
          <FolderOpen />
          {label}
        </Button>
      </DialogTrigger>
      <DialogContent className="max-h-[85svh] grid-rows-[auto_minmax(0,1fr)] sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>Select a folder</DialogTitle>
          <DialogDescription>
            Open folders until you reach the one you want, or tick several to add them all.
          </DialogDescription>
        </DialogHeader>
        {/* The content is unmounted while closed, so every opening starts from the typed path. */}
        <FolderList
          startPath={path}
          onCancel={() => setOpen(false)}
          onSelect={(selected) => {
            setOpen(false);
            onSelect(selected);
          }}
          onAddFolders={(folders) => {
            setOpen(false);
            onAddFolders(folders);
          }}
        />
      </DialogContent>
    </Dialog>
  );
}

interface FolderListProps {
  startPath: string;
  onCancel: () => void;
  onSelect: (path: string) => void;
  onAddFolders: (folders: string[]) => void;
}

interface Browsing {
  home: string;
  listing: DirListing;
}

/** Opens the start folder; one the service refuses (unknown, outside home) opens home. */
async function openStart(startPath: string): Promise<Browsing> {
  const root = await listDirs();
  const wanted = normalizePath(startPath);
  if (!wanted) return { home: root.path, listing: root };
  try {
    return { home: root.path, listing: await listDirs(wanted) };
  } catch (error) {
    if (!(error instanceof ApiError)) throw error;
    return { home: root.path, listing: root };
  }
}

function FolderList({ startPath, onCancel, onSelect, onAddFolders }: FolderListProps) {
  const [browsing, setBrowsing] = useState<Browsing>();
  // The folder asked for last, so a failed load can be retried.
  const [target, setTarget] = useState<string>();
  const [typed, setTyped] = useState("");
  const [filter, setFilter] = useState("");
  // Kept while browsing, so folders from different places can be added together.
  const [ticked, setTicked] = useState<string[]>([]);
  const request = useRequest();

  function show(next: Browsing) {
    setBrowsing(next);
    setTyped(next.listing.path);
    setFilter("");
  }

  function load(folder: string | undefined) {
    setTarget(folder);
    const home = browsing?.home;
    void request.run(
      async () =>
        home && folder ? { home, listing: await listDirs(folder) } : openStart(startPath),
      show,
    );
  }

  /** Goes to a typed or pasted path; the service refuses a missing one or one outside home. */
  function jump(path: string) {
    if (path.trim()) load(normalizePath(path) || "/");
  }

  function tick(folder: string, checked: boolean) {
    setTicked((current) =>
      checked ? [...current, folder] : current.filter((item) => item !== folder),
    );
  }

  // Loads once per opening; later loads are started by the user.
  useEffect(() => load(undefined), []);

  const parent = browsing?.listing.parent;

  return (
    <div className="flex min-h-0 flex-col gap-3">
      {browsing && (
        <>
          <div className="flex gap-2">
            {/* Not a form: its submit would bubble to the path form around the browser. */}
            <Input
              aria-label="Folder path"
              className="font-mono"
              value={typed}
              onFocus={(event) => event.target.select()}
              onChange={(event) => {
                setTyped(event.target.value);
                const { inputType } = event.nativeEvent as InputEvent;
                if (inputType === "insertFromPaste") jump(event.target.value);
              }}
              onKeyDown={(event) => {
                if (event.key !== "Enter") return;
                event.preventDefault();
                jump(typed);
              }}
            />
            <Button variant="secondary" disabled={!typed.trim()} onClick={() => jump(typed)}>
              Go
            </Button>
          </div>
          <div className="flex items-start gap-2">
            <Button
              variant="outline"
              size="sm"
              disabled={!parent || request.busy}
              onClick={() => parent && load(parent)}
            >
              <ArrowUp />
              Up
            </Button>
            <PathCrumbs home={browsing.home} path={browsing.listing.path} onOpen={load} />
          </div>
          <Input
            type="search"
            aria-label="Filter folders by name"
            placeholder="Filter by name"
            value={filter}
            onChange={(event) => setFilter(event.target.value)}
          />
        </>
      )}
      {request.error && (
        <div className="flex items-start justify-between gap-3">
          <FormError message={request.error} />
          <Button variant="outline" size="sm" onClick={() => load(target)}>
            Retry
          </Button>
        </div>
      )}
      <div className="h-64 min-h-0 overflow-auto rounded-lg border p-1" aria-busy={request.busy}>
        {request.busy ? (
          <p className="p-2 text-muted-foreground">Loading…</p>
        ) : (
          browsing && (
            <FolderRows
              listing={browsing.listing}
              filter={filter}
              ticked={ticked}
              onTick={tick}
              onOpen={load}
            />
          )
        )}
      </div>
      {ticked.length > 0 && (
        <div className="flex items-center justify-between gap-3 text-sm">
          <span className="min-w-0 break-all text-muted-foreground">
            Ticked: {ticked.map(folderName).join(", ")}
          </span>
          <Button variant="ghost" size="sm" onClick={() => setTicked([])}>
            Clear
          </Button>
        </div>
      )}
      <DialogFooter>
        <Button variant="outline" onClick={onCancel}>
          Cancel
        </Button>
        <Button
          variant={ticked.length > 0 ? "outline" : "default"}
          // After a refused path the listing is still the previous folder, not the typed one.
          disabled={!browsing || request.busy || request.error !== undefined}
          onClick={() => browsing && onSelect(browsing.listing.path)}
        >
          Select this folder
        </Button>
        {ticked.length > 0 && (
          <Button onClick={() => onAddFolders(ticked)}>Add {plural(ticked.length, "folder")}</Button>
        )}
      </DialogFooter>
    </div>
  );
}

interface PathCrumbsProps {
  home: string;
  path: string;
  onOpen: (path: string) => void;
}

/** The home folder, then one clickable part per folder below it. */
function PathCrumbs({ home, path, onOpen }: PathCrumbsProps) {
  const below = path.slice(home.length).split("/").filter(Boolean);
  const crumbs = [home, ...below.map((_, i) => `${home}/${below.slice(0, i + 1).join("/")}`)];

  return (
    <Breadcrumb aria-label="Current folder" className="min-w-0 pt-1">
      <BreadcrumbList>
        {crumbs.map((crumb) => {
          const label = crumb === home ? home : folderName(crumb);
          return (
            <Fragment key={crumb}>
              {crumb !== home && <BreadcrumbSeparator />}
              <BreadcrumbItem className="min-w-0 break-all">
                {crumb === path ? (
                  <BreadcrumbPage>{label}</BreadcrumbPage>
                ) : (
                  <BreadcrumbLink asChild>
                    <button type="button" onClick={() => onOpen(crumb)}>
                      {label}
                    </button>
                  </BreadcrumbLink>
                )}
              </BreadcrumbItem>
            </Fragment>
          );
        })}
      </BreadcrumbList>
    </Breadcrumb>
  );
}

interface FolderRowsProps {
  listing: DirListing;
  filter: string;
  ticked: string[];
  onTick: (folder: string, checked: boolean) => void;
  onOpen: (path: string) => void;
}

function FolderRows({ listing, filter, ticked, onTick, onOpen }: FolderRowsProps) {
  const needle = filter.trim().toLowerCase();
  const shown = listing.dirs.filter((dir) => dir.name.toLowerCase().includes(needle));

  if (shown.length === 0) {
    return (
      <p className="p-2 text-muted-foreground">{needle ? "No folder matches." : "No subfolders."}</p>
    );
  }

  return (
    <ul>
      {shown.map(({ name, isGitRepo }) => {
        const folder = `${listing.path}/${name}`;
        return (
          <li key={name} className="flex items-center gap-1 pl-2">
            <input
              type="checkbox"
              className="size-4 shrink-0 accent-primary"
              aria-label={`Tick ${name}`}
              checked={ticked.includes(folder)}
              onChange={(event) => onTick(folder, event.target.checked)}
            />
            <Button
              variant="ghost"
              className="min-w-0 flex-1 justify-start"
              onClick={() => onOpen(folder)}
            >
              <Folder />
              <span className="truncate">{name}</span>
              {isGitRepo && (
                <Badge variant="outline" className="ml-auto">
                  git
                </Badge>
              )}
            </Button>
          </li>
        );
      })}
    </ul>
  );
}
