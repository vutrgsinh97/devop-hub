import { useRef, useState } from "react";
import { errorMessage } from "@/api/client";

/** Pending and error state of a form request; only the latest request is applied. */
export function useRequest() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const latest = useRef(0);

  /** Forgets the running request and the error, e.g. when the input changes. */
  function reset() {
    latest.current += 1;
    setBusy(false);
    setError(undefined);
  }

  async function run<T>(task: () => Promise<T>, onDone: (value: T) => void) {
    const id = (latest.current += 1);
    setBusy(true);
    setError(undefined);
    try {
      const value = await task();
      if (id !== latest.current) return;
      setBusy(false);
      onDone(value);
    } catch (failure) {
      if (id !== latest.current) return;
      setBusy(false);
      setError(errorMessage(failure));
    }
  }

  return { busy, error, setError, run, reset };
}
