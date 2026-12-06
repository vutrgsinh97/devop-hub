import { MoreHorizontal, Pencil, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";

export interface MenuEntry {
  label: string;
  /** Removing entries are set apart and marked as destructive. */
  removes?: boolean;
  disabled?: boolean;
  onSelect: () => void;
}

/** A "…" button with the edit and remove entries of one thing. */
export function ActionMenu({
  label,
  entries,
  onOpen,
}: {
  label: string;
  entries: MenuEntry[];
  /** Called each time the menu opens, e.g. to load what its entries depend on. */
  onOpen?: () => void;
}) {
  const items = (removes: boolean) =>
    entries
      .filter((entry) => Boolean(entry.removes) === removes)
      .map((entry) => (
        <DropdownMenuItem
          key={entry.label}
          variant={removes ? "destructive" : "default"}
          disabled={entry.disabled}
          onSelect={entry.onSelect}
        >
          {removes ? <Trash2 /> : <Pencil />}
          {entry.label}
        </DropdownMenuItem>
      ));

  return (
    // Not modal: the entries open dialogs, which take over the focus themselves.
    <DropdownMenu modal={false} onOpenChange={(open) => open && onOpen?.()}>
      <DropdownMenuTrigger asChild>
        <Button variant="ghost" size="icon-sm" aria-label={label}>
          <MoreHorizontal />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-64">
        {items(false)}
        <DropdownMenuSeparator />
        {items(true)}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
