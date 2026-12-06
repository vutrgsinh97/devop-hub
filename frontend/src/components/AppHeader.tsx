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
  workspaces: "Workspaces",
  logs: "Logs",
  settings: "Settings",
};

interface AppHeaderProps {
  page: Page;
  workspaces: Workspace[];
  onNavigate: Navigate;
  onNewWorkspace: () => void;
}

export function AppHeader({ page, workspaces, onNavigate, onNewWorkspace }: AppHeaderProps) {
  return (
    <header className="flex h-14 shrink-0 items-center gap-3 border-b px-4">
      <SidebarTrigger />
      <Separator orientation="vertical" className="my-auto h-4" />
      <Breadcrumb className="min-w-0">
        <BreadcrumbList className="flex-nowrap">
          {page.kind === "workspace" ? (
            <>
              <BreadcrumbItem>
                <BreadcrumbLink asChild>
                  <button type="button" onClick={() => onNavigate({ kind: "workspaces" })}>
                    Workspaces
                  </button>
                </BreadcrumbLink>
              </BreadcrumbItem>
              <BreadcrumbSeparator />
              <BreadcrumbItem>
                <BreadcrumbPage>
                  {workspaces.find((workspace) => workspace.id === page.workspaceId)?.name}
                </BreadcrumbPage>
              </BreadcrumbItem>
            </>
          ) : (
            <BreadcrumbItem>
              <BreadcrumbPage>{pageTitles[page.kind]}</BreadcrumbPage>
            </BreadcrumbItem>
          )}
        </BreadcrumbList>
      </Breadcrumb>
      <div className="ml-auto flex items-center gap-2">
        <div className="hidden sm:block">
          <HubSearch workspaces={workspaces} onSelect={onNavigate} />
        </div>
        <ThemeToggle />
        <Button onClick={onNewWorkspace}>
          <Plus />
          New workspace
        </Button>
      </div>
    </header>
  );
}
