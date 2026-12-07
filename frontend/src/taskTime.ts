export function timeAgo(time: number): string {
  const minutes = Math.floor((Date.now() - time) / 60_000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} h ago`;
  return `${Math.floor(hours / 24)} d ago`;
}

/** `YYYY-MM-DD` as `dd/MM/yyyy`. */
export function formatDate(date: string): string {
  return date.split("-").reverse().join("/");
}

/** How far a `YYYY-MM-DD` deadline is from today on this machine. */
export function deadline(date: string): { past: boolean; distance: string } {
  const [year = 0, month = 1, day = 1] = date.split("-").map(Number);
  const now = new Date();
  // Both as UTC midnights, so that a change of clocks cannot shorten a day.
  const today = Date.UTC(now.getFullYear(), now.getMonth(), now.getDate());
  const days = Math.round((Date.UTC(year, month - 1, day) - today) / 86_400_000);
  if (days === 0) return { past: false, distance: "today" };
  const count = `${Math.abs(days)} ${Math.abs(days) === 1 ? "day" : "days"}`;
  return { past: days < 0, distance: days < 0 ? `${count} late` : `in ${count}` };
}
