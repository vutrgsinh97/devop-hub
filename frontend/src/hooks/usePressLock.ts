import { useCallback, useEffect, useState } from "react";

const PRESS_LOCK_MS = 1000;

/**
 * Keeps buttons that move under the pointer from being pressed by mistake: locked for a second
 * after `lock()`, and whenever `layout` (what stands where) changes.
 */
export function usePressLock(layout: string) {
  // A new object each time, so locking again restarts the second.
  const [started, setStarted] = useState<object>();
  const [seen, setSeen] = useState(layout);
  // During render, so the buttons are never drawn enabled in their new places.
  if (seen !== layout) {
    setSeen(layout);
    setStarted({});
  }
  useEffect(() => {
    if (!started) return;
    const timer = setTimeout(() => setStarted(undefined), PRESS_LOCK_MS);
    return () => clearTimeout(timer);
  }, [started]);
  const lock = useCallback(() => setStarted({}), []);
  return { locked: started !== undefined, lock };
}
