import {
  Activity,
  Bot,
  Container,
  FolderGit2,
  FolderKanban,
  LayoutDashboard,
  ListOrdered,
  ListTodo,
  Plus,
  Rocket,
  ScrollText,
  Server,
  Settings,
  type LucideIcon,
} from "lucide-react";
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupContent,
  SidebarGroupLabel,
  SidebarHeader,
  SidebarMenu,
  SidebarMenuBadge,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarRail,
} from "@/components/ui/sidebar";
import { APP_NAME, serviceAddress, versionLabel } from "@/appInfo";
import type { Connection } from "@/hooks/useHub";
import { cn } from "@/lib/utils";
import { runningServices, workspaceServices, type Runtimes } from "@/metrics";
import type { Navigate, Page } from "@/navigation";
import type { ServiceInfo, Workspace } from "@/types";

const comingLater: { label: string; when: string; icon: LucideIcon }[] = [
  { label: "Agents", when: "Later version", icon: Bot },
  { label: "Docker", when: "Later version", icon: Container },
  { label: "Deploy", when: "Later version", icon: Rocket },
  { label: "Monitoring", when: "Later version", icon: Activity },
];

function serviceState(connection: Connection, address: string): { label: string; dot: string } {
  switch (connection) {
    case "connecting":
      return { label: `Connecting to ${address}`, dot: "animate-pulse bg-warning" };
    case "online":
      return { label: `Running on ${address}`, dot: "bg-success" };
    case "offline":
      return { label: `Not running on ${address}`, dot: "bg-destructive" };
  }
}

interface AppSidebarProps {
  page: Page;
  connection: Connection;
  /** Undefined until the service has answered once. */
  info: ServiceInfo | undefined;
  workspaces: Workspace[];
  runtimes: Runtimes;
  /** Task items not marked seen yet. */
  unseenTasks: number;
  onNavigate: Navigate;
  onNewWorkspace: () => void;
}

export function AppSidebar({
  page,
  connection,
  info,
  workspaces,
  runtimes,
  unseenTasks,
  onNavigate,
  onNewWorkspace,
}: AppSidebarProps) {
  const state = serviceState(connection, serviceAddress(info));
  return (
    <Sidebar collapsible="icon" variant="inset">
      <SidebarHeader>
        <SidebarMenu>
          <SidebarMenuItem>
            <SidebarMenuButton size="lg" onClick={() => onNavigate({ kind: "overview" })}>
              <span className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-sidebar-primary text-sidebar-primary-foreground">
                <Server />
              </span>
              <span className="grid leading-tight">
                <span className="font-semibold">{APP_NAME}</span>
                <span className="text-xs text-muted-foreground">{versionLabel(info)}</span>
              </span>
            </SidebarMenuButton>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarHeader>

      <SidebarContent>
        <SidebarGroup>
          <SidebarGroupLabel>General</SidebarGroupLabel>
          <SidebarGroupContent>
            <SidebarMenu>
              <NavItem
                label="Overview"
                icon={LayoutDashboard}
                active={page.kind === "overview"}
                onClick={() => onNavigate({ kind: "overview" })}
              />
              <NavItem
                label="Tasks"
                icon={ListTodo}
                active={page.kind === "tasks"}
                badge={unseenTasks}
                onClick={() => onNavigate({ kind: "tasks" })}
              />
              <NavItem
                label="Logs"
                icon={ScrollText}
                active={page.kind === "logs"}
                onClick={() => onNavigate({ kind: "logs" })}
              />
              <NavItem
                label="Worktrees"
                icon={FolderGit2}
                active={page.kind === "worktrees"}
                onClick={() => onNavigate({ kind: "worktrees" })}
              />
              <NavItem
                label="Queue"
                icon={ListOrdered}
                active={page.kind === "queue"}
                onClick={() => onNavigate({ kind: "queue" })}
              />
              <NavItem
                label="Settings"
                icon={Settings}
                active={page.kind === "settings"}
                onClick={() => onNavigate({ kind: "settings" })}
              />
            </SidebarMenu>
          </SidebarGroupContent>
        </SidebarGroup>

        <SidebarGroup>
          <SidebarGroupLabel>Workspaces</SidebarGroupLabel>
          <SidebarGroupContent>
            <SidebarMenu>
              {workspaces.map((workspace) => (
                <WorkspaceItem
                  key={workspace.id}
                  name={workspace.name}
                  running={runningServices(workspaceServices(workspace), runtimes).length > 0}
                  active={page.kind === "workspace" && page.workspaceId === workspace.id}
                  onClick={() => onNavigate({ kind: "workspace", workspaceId: workspace.id })}
                />
              ))}
              <NavItem label="New workspace" icon={Plus} active={false} onClick={onNewWorkspace} />
            </SidebarMenu>
          </SidebarGroupContent>
        </SidebarGroup>

        <SidebarGroup>
          <SidebarGroupLabel>Coming later</SidebarGroupLabel>
          <SidebarGroupContent>
            <SidebarMenu>
              {comingLater.map(({ label, when, icon: Icon }) => (
                <SidebarMenuItem key={label}>
                  {/* aria-disabled, not disabled: the tooltip still needs hover and focus. */}
                  <SidebarMenuButton
                    aria-disabled
                    className="aria-disabled:pointer-events-auto aria-disabled:cursor-not-allowed"
                    tooltip={{ children: when, hidden: false }}
                  >
                    <Icon />
                    <span>{label}</span>
                  </SidebarMenuButton>
                </SidebarMenuItem>
              ))}
            </SidebarMenu>
          </SidebarGroupContent>
        </SidebarGroup>
      </SidebarContent>

      <SidebarFooter>
        <SidebarMenu>
          <SidebarMenuItem>
            <SidebarMenuButton asChild tooltip={state.label}>
              <div>
                <span className="flex size-4 shrink-0 items-center justify-center">
                  <span aria-hidden className={cn("size-2 rounded-full", state.dot)} />
                </span>
                <span className="text-xs">{state.label}</span>
              </div>
            </SidebarMenuButton>
          </SidebarMenuItem>
        </SidebarMenu>
      </SidebarFooter>
      <SidebarRail />
    </Sidebar>
  );
}

interface NavItemProps {
  label: string;
  icon: LucideIcon;
  active: boolean;
  /** A count shown at the end of the item; hidden when zero. */
  badge?: number;
  onClick: () => void;
}

function NavItem({ label, icon: Icon, active, badge = 0, onClick }: NavItemProps) {
  return (
    <SidebarMenuItem>
      <SidebarMenuButton isActive={active} tooltip={label} onClick={onClick}>
        <Icon />
        <span>{label}</span>
      </SidebarMenuButton>
      {badge > 0 && (
        <SidebarMenuBadge>
          {badge}
          <span className="sr-only"> unseen</span>
        </SidebarMenuBadge>
      )}
    </SidebarMenuItem>
  );
}

interface WorkspaceItemProps {
  name: string;
  running: boolean;
  active: boolean;
  onClick: () => void;
}

function WorkspaceItem({ name, running, active, onClick }: WorkspaceItemProps) {
  return (
    <SidebarMenuItem>
      <SidebarMenuButton
        isActive={active}
        tooltip={running ? `${name} (running)` : name}
        onClick={onClick}
      >
        <FolderKanban />
        <span>{name}</span>
      </SidebarMenuButton>
      {running && (
        // On the icon's corner when the sidebar is collapsed to icons.
        <span className="pointer-events-none absolute top-3 right-2 size-2 rounded-full bg-success shadow-running group-data-[collapsible=icon]:top-1 group-data-[collapsible=icon]:right-1">
          <span className="sr-only">{name} has running services</span>
        </span>
      )}
    </SidebarMenuItem>
  );
}
