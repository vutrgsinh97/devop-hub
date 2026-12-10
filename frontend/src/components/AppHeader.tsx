import type { ReactNode } from "react";
import { Plus } from "lucide-react";
import { HubSearch } from "@/components/HubSearch";
import { ThemeToggle } from "@/components/ThemeToggle";
import {
  Breadcrumb,
  BreadcrumbItem,
  BreadcrumbLink,
  BreadcrumbList,
  BreadcrumbPage,
  BreadcrumbSeparator,
} from "@/components/ui/breadcrumb";
import { Button } from "@/components/ui/button";
import { Separator } from "@/components/ui/separator";
import { SidebarTrigger } from "@/components/ui/sidebar";
import type { Navigate, Page } from "@/navigation";
import type { Workspace } from "@/types";

const pageTitles: Record<Exclude<Page["kind"], "workspace">, string> = {
  overview: "Overview",
  tasks: "Tasks",
  workspaces: "Workspaces",
  logs: "Logs",
  worktrees: "Worktrees",
  queue: "Queue",
  settings: "Settings",
};

interface AppHeaderProps {
  page: Page;
  workspaces: Workspace[];
  /** The notification bell. */
  bell: ReactNode;
  onNavigate: Navigate;
  onNewWorkspace: () => void;
}

export function AppHeader({ page, workspaces, bell, onNavigate, onNewWorkspace }: AppHeaderProps) {
  const title =
    page.kind === "workspace"
      ? workspaces.find((workspace) => workspace.id === page.workspaceId)?.name
      : pageTitles[page.kind];
  return (
    <header className="flex h-14 shrink-0 items-center gap-3 border-b px-4">
      <SidebarTrigger />
      <Separator orientation="vertical" className="my-auto h-4" />
      {/* From `md` it takes the free width, so its parts can react to how much that is. */}
      <Breadcrumb className="min-w-0 md:@container/crumbs md:flex-1">
        <BreadcrumbList className="flex-nowrap">
          {page.kind === "workspace" && (
            <>
              {/* Too narrow to read both parts: only the current page is left. */}
              <BreadcrumbItem className="@max-[12rem]/crumbs:hidden md:min-w-0">
                <BreadcrumbLink asChild>
                  <button
                    type="button"
                    className="md:truncate"
                    title="Workspaces"
                    onClick={() => onNavigate({ kind: "workspaces" })}
                  >
                    Workspaces
                  </button>
                </BreadcrumbLink>
              </BreadcrumbItem>
              <BreadcrumbSeparator className="@max-[12rem]/crumbs:hidden" />
            </>
          )}
          <BreadcrumbItem className="md:min-w-0">
            <BreadcrumbPage className="md:truncate" title={title}>
              {title}
            </BreadcrumbPage>
          </BreadcrumbItem>
        </BreadcrumbList>
      </Breadcrumb>
      <div className="ml-auto flex items-center gap-2">
        <div className="hidden sm:block">
          <HubSearch workspaces={workspaces} onSelect={onNavigate} />
        </div>
        {bell}
        <ThemeToggle />
        <Button onClick={onNewWorkspace}>
          <Plus />
          New workspace
        </Button>
      </div>
    </header>
  );
}
