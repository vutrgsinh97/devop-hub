/** `undefined` where the browser has no notifications. */
export function notificationPermission(): NotificationPermission | undefined {
  return "Notification" in window ? Notification.permission : undefined;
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
