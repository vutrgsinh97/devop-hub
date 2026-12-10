import type { ComponentProps } from "react";
import { Bell } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useNotificationPermission } from "@/hooks/useNotificationPermission";
import { requestNotificationPermission } from "@/notifications";

/**
 * Shown until the user has answered: browsers ask only after a click. Takes button props, so
 * that it can also be a menu item.
 */
export function EnableNotifications({ onClick, ...props }: ComponentProps<typeof Button>) {
  const permission = useNotificationPermission();
  if (permission !== "default") return null;
  return (
    <Button
      variant="outline"
      {...props}
      onClick={(event) => {
        onClick?.(event);
        requestNotificationPermission();
      }}
    >
      <Bell />
      Enable notifications
    </Button>
  );
}
