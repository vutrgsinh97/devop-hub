import type { ComponentProps } from "react";
import { Hammer, Play, RefreshCw, RotateCw, Square, type LucideIcon } from "lucide-react";
import { Button } from "@/components/ui/button";
import { actionLabels, canRunAction } from "@/serviceActions";
import type { Service, ServiceAction, ServiceRuntime } from "@/types";

interface ActionButton {
  icon: LucideIcon;
  variant: ComponentProps<typeof Button>["variant"];
}

const buttons: Record<ServiceAction, ActionButton> = {
  run: { icon: Play, variant: "success" },
  stop: { icon: Square, variant: "destructive" },
  restart: { icon: RotateCw, variant: "warning" },
  build: { icon: Hammer, variant: "info" },
  buildRestart: { icon: RefreshCw, variant: "info" },
};

interface ServiceActionsProps {
  service: Service;
  /** Names the service for screen readers; service names repeat across sources. */
  name: string;
  runtime: ServiceRuntime;
  actions: ServiceAction[];
  onAction: (service: Service, action: ServiceAction) => void;
}

export function ServiceActions({ service, name, runtime, actions, onAction }: ServiceActionsProps) {
  return (
    <div className="flex justify-end gap-1">
      {actions.map((action) => {
        const { icon: Icon, variant } = buttons[action];
        const label = actionLabels[action];
        return (
          <Button
            key={action}
            size="sm"
            variant={variant}
            aria-label={`${label} ${name}`}
            disabled={!canRunAction(action, service, runtime)}
            // Acting on a service must not also select its row.
            onClick={(event) => {
              event.stopPropagation();
              onAction(service, action);
            }}
          >
            <Icon />
            {label}
          </Button>
        );
      })}
    </div>
  );
}
