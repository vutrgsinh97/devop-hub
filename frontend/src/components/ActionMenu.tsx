import { Fragment } from "react";
import { MoreHorizontal, Pencil, Trash2, type LucideIcon } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";

/** A set of entries under a heading, such as the Git actions of one repository. */
export interface MenuGroup {
  id: string;
  label: string;
  /** The heading when the menu has several groups, which must then be told apart. */
  distinctLabel: string;
}

export interface MenuEntry {
  label: string;
  /** Missing: a pencil, or a bin for an entry that removes. */
  icon?: LucideIcon;
  group?: MenuGroup;
  /** Removing entries are set apart and marked as destructive. */
  removes?: boolean;
  disabled?: boolean;
  onSelect: () => void;
}

/** The headed groups first, then the other entries, then the removing ones. */
function sectionsOf(entries: MenuEntry[]) {
  const groups = new Map<string, { group: MenuGroup; entries: MenuEntry[] }>();
  for (const entry of entries) {
    if (!entry.group) continue;
    const section = groups.get(entry.group.id) ?? { group: entry.group, entries: [] };
    section.entries.push(entry);
    groups.set(entry.group.id, section);
  }
  const others = entries.filter((entry) => !entry.group);
  return [
    ...groups.values(),
    { group: undefined, entries: others.filter((entry) => !entry.removes) },
    { group: undefined, entries: others.filter((entry) => entry.removes) },
  ].filter((section) => section.entries.length > 0);
}

/** A "…" button with the edit and remove entries of one thing. */
export function ActionMenu({
  label,
  entries,
  onOpen,
  onClose,
}: {
  label: string;
  entries: MenuEntry[];
  /** Called each time the menu opens, e.g. to load what its entries depend on. */
  onOpen?: () => void;
  onClose?: () => void;
}) {
  function item({ label, icon, removes, disabled, onSelect }: MenuEntry) {
    const Icon = icon ?? (removes ? Trash2 : Pencil);
    return (
      <DropdownMenuItem
        key={label}
        variant={removes ? "destructive" : "default"}
        disabled={disabled}
        onSelect={onSelect}
      >
        <Icon />
        {label}
      </DropdownMenuItem>
    );
  }

  const sections = sectionsOf(entries);
  const severalGroups = sections.filter((section) => section.group).length > 1;
  const heading = (group: MenuGroup) => (severalGroups ? group.distinctLabel : group.label);

  return (
    // Not modal: the entries open dialogs, which take over the focus themselves.
    <DropdownMenu modal={false} onOpenChange={(open) => (open ? onOpen?.() : onClose?.())}>
      <DropdownMenuTrigger asChild>
        <Button variant="neutral" size="icon-sm" aria-label={label}>
          <MoreHorizontal />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-64">
        {sections.map(({ group, entries: listed }, index) => (
          <Fragment key={group?.id ?? (listed[0].removes ? "remove" : "edit")}>
            {index > 0 && <DropdownMenuSeparator />}
            <DropdownMenuGroup>
              {group && (
                <DropdownMenuLabel className="truncate" title={heading(group)}>
                  {heading(group)}
                </DropdownMenuLabel>
              )}
              {listed.map(item)}
            </DropdownMenuGroup>
          </Fragment>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
