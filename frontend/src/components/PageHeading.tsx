import type { ReactNode } from "react";

interface PageHeadingProps {
  title: string;
  description: ReactNode;
  children?: ReactNode;
}

export function PageHeading({ title, description, children }: PageHeadingProps) {
  return (
    <div className="flex flex-wrap items-center justify-between gap-3">
      <div className="min-w-0">
        <h1 className="text-xl font-semibold tracking-tight">{title}</h1>
        <p className="truncate text-sm text-muted-foreground">{description}</p>
      </div>
      {children}
    </div>
  );
}
