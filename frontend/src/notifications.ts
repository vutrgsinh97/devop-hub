/** `undefined` where the browser has no notifications. */
export function notificationPermission(): NotificationPermission | undefined {
  return "Notification" in window ? Notification.permission : undefined;
}

const permissionListeners = new Set<() => void>();

/** Called when the user has answered a request made here. Returns how to stop. */
export function onPermissionAnswer(listener: () => void): () => void {
  permissionListeners.add(listener);
  return () => permissionListeners.delete(listener);
}

export function requestNotificationPermission() {
  void Notification.requestPermission().then(() => permissionListeners.forEach((call) => call()));
}

/** Does nothing unless the user allowed notifications. A click brings this tab to the front. */
export function showNotification(title: string, onClick: () => void) {
  if (notificationPermission() !== "granted") return;
  const notification = new Notification(title);
  notification.onclick = () => {
    window.focus();
    notification.close();
    onClick();
  };
}
