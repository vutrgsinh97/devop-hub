import { X } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { Notice } from "@/hooks/useHub";
import { actionLabels } from "@/serviceActions";
import { serviceLabel, servicesOf } from "@/sources";
import type { Workspace } from "@/types";

interface NoticesProps {
  notices: Notice[];
  workspaces: Workspace[];
  onDismiss: (id: number) => void;
}

export function Notices({ notices, workspaces, onDismiss }: NoticesProps) {
  const services = workspaces.flatMap(servicesOf);

  function title({ serviceId, action }: Notice): string {
    const item = services.find(({ service }) => service.id === serviceId);
    return [
      item && serviceLabel(item.source, item.service),
      action && `${actionLabels[action]} failed`,
    ]
      .filter(Boolean)
      .join(" — ");
  }

  return notices.map((notice) => (
    <div
      key={notice.id}
      role="alert"
      className="flex shrink-0 items-start justify-between gap-3 rounded-lg border border-destructive/50 p-3 text-sm"
    >
      <p className="min-w-0 break-words whitespace-pre-line">
        {title(notice) && <span className="font-medium">{title(notice)}: </span>}
        {notice.message}
      </p>
      <Button
        variant="ghost"
        size="icon-sm"
        aria-label="Dismiss"
        onClick={() => onDismiss(notice.id)}
      >
        <X />
      </Button>
    </div>
  ));
}
