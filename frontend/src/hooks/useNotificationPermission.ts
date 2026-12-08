import { useSyncExternalStore } from "react";
import { notificationPermission, onPermissionAnswer } from "@/notifications";

/** `notificationPermission`, kept up to date when the user answers. */
export function useNotificationPermission() {
  return useSyncExternalStore(onPermissionAnswer, notificationPermission);
}
