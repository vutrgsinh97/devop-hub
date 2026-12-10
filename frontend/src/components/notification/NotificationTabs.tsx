export const bellTabs = ["all", "gitlab", "redmine", "services"] as const;

export type BellTab = (typeof bellTabs)[number];

const tabLabels: Record<BellTab, string> = {
  all: "All",
  gitlab: "GitLab",
  redmine: "Redmine",
  services: "Services",
};

interface NotificationTabsProps {
  active: BellTab;
  unread: Record<BellTab, number>;
  onChange: (tab: BellTab) => void;
}

/**
 * Plain buttons, not menu items: Up and Down stay on the rows. A menu blocks Tab, so the
 * keyboard changes tabs with Left and Right, handled by the menu content.
 */
export function NotificationTabs({ active, unread, onChange }: NotificationTabsProps) {
  return (
    <div className="flex shrink-0 gap-1 border-b px-1">
      {bellTabs.map((tab) => (
        <button
          key={tab}
          type="button"
          aria-pressed={tab === active}
          className={`-mb-px flex items-center gap-1 border-b-2 px-2 py-1.5 text-xs font-medium ${
            tab === active
              ? "border-primary text-foreground"
              : "border-transparent text-muted-foreground hover:text-foreground"
          }`}
          // The focus stays in the menu, so the arrow keys keep working after a click.
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => onChange(tab)}
        >
          {tabLabels[tab]}
          {unread[tab] > 0 && <span className="text-primary">{unread[tab]}</span>}
        </button>
      ))}
    </div>
  );
}
