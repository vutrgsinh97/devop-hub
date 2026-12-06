import { createContext, useContext, useEffect, useState, type ReactNode } from "react";
import { Dialog, DialogContent } from "@/components/ui/dialog";

const LockContext = createContext<(locked: boolean) => void>(() => {});

/** Keeps the surrounding dialog open while a change is being saved. */
export function useDialogLock(busy: boolean) {
  const setLocked = useContext(LockContext);
  useEffect(() => {
    setLocked(busy);
    return () => setLocked(false);
  }, [busy, setLocked]);
}

interface LockableDialogProps {
  open: boolean;
  onClose: () => void;
  className?: string;
  children: ReactNode;
}

export function LockableDialog({ open, onClose, className, children }: LockableDialogProps) {
  const [locked, setLocked] = useState(false);

  return (
    <Dialog open={open} onOpenChange={(next) => !next && !locked && onClose()}>
      <DialogContent className={className} showCloseButton={!locked}>
        <LockContext value={setLocked}>{children}</LockContext>
      </DialogContent>
    </Dialog>
  );
}
