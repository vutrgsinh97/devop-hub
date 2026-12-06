import { Plus } from "lucide-react";
import { PageHeading } from "@/components/PageHeading";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { runningServices, workspaceServices, type Runtimes } from "@/metrics";
import type { Navigate } from "@/navigation";
import type { Workspace } from "@/types";

interface WorkspacesPageProps {
  workspaces: Workspace[];
  runtimes: Runtimes;
  onNavigate: Navigate;
  onNewWorkspace: () => void;
}

export function WorkspacesPage({
  workspaces,
  runtimes,
  onNavigate,
  onNewWorkspace,
}: WorkspacesPageProps) {
  return (
    <>
      <PageHeading title="Workspaces" description="Groups of source folders you created.">
        <Button onClick={onNewWorkspace}>
          <Plus />
          New workspace
        </Button>
      </PageHeading>
      <Card className="shrink-0">
        <CardContent>
          <Table aria-label="Workspaces">
            <TableHeader>
              <TableRow>
                <TableHead>Name</TableHead>
                <TableHead className="text-right">Sources</TableHead>
                <TableHead className="text-right">Services</TableHead>
                <TableHead className="text-right">Running</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {workspaces.map((workspace) => {
                const services = workspaceServices(workspace);
                const open = () => onNavigate({ kind: "workspace", workspaceId: workspace.id });
                return (
                  <TableRow key={workspace.id} className="cursor-pointer" onClick={open}>
                    <TableCell>
                      {/* A real button so the row can also be opened from the keyboard. */}
                      <Button variant="link" className="px-0">
                        {workspace.name}
                      </Button>
                    </TableCell>
                    <TableCell className="text-right tabular-nums">
                      {workspace.sources.length}
                    </TableCell>
                    <TableCell className="text-right tabular-nums">{services.length}</TableCell>
                    <TableCell className="text-right tabular-nums">
                      {runningServices(services, runtimes).length}
                    </TableCell>
                  </TableRow>
                );
              })}
            </TableBody>
          </Table>
        </CardContent>
      </Card>
    </>
  );
}
