import { useEffect, useState } from "react";
import { Check, Copy } from "lucide-react";
import { Button } from "@/components/ui/button";

const labels = { idle: "Copy for agent", copied: "Copied", failed: "Copy failed" };

export function CopyPromptButton({ text }: { text: string }) {
  const [state, setState] = useState<keyof typeof labels>("idle");
  // Bumped on every click result so a repeat click restarts the 2 s timer.
  const [resultCount, setResultCount] = useState(0);
  const Icon = state === "copied" ? Check : Copy;

  useEffect(() => {
    if (state === "idle") return;
    const timer = setTimeout(() => setState("idle"), 2000);
    return () => clearTimeout(timer);
  }, [state, resultCount]);

  async function copy() {
    try {
      await navigator.clipboard.writeText(text);
      setState("copied");
    } catch {
      setState("failed");
    }
    setResultCount((n) => n + 1);
  }

  return (
    <>
      <Button variant="ghost" size="sm" className="min-w-40" onClick={() => void copy()}>
        <Icon />
        {labels[state]}
      </Button>
      <span role="status" aria-live="polite" className="sr-only">
        {state === "idle" ? "" : labels[state]}
      </span>
    </>
  );
}
