import { Plus } from "lucide-react";
import { changeRow, emptyRow, type Row } from "@/components/serviceRows";
import { SuggestionRow } from "@/components/SuggestionRow";
import { Button } from "@/components/ui/button";

interface SuggestionListProps {
  rows: Row[];
  onChange: (rows: Row[]) => void;
  /** Rows can be left out of saving with a checkbox. */
  tickable?: boolean;
  emptyMessage?: string;
}

export function SuggestionList({
  rows,
  onChange,
  tickable = false,
  emptyMessage = "No services here. Add one, or scan again for suggestions.",
}: SuggestionListProps) {
  function patch(key: number, change: Partial<Row>) {
    onChange(rows.map((row) => (row.key === key ? changeRow(row, change) : row)));
  }

  return (
    <>
      {rows.length === 0 && <p className="text-sm text-muted-foreground">{emptyMessage}</p>}
      {rows.map((row) => (
        <SuggestionRow
          key={row.key}
          draft={row}
          ticked={row.ticked}
          onTick={tickable ? (ticked) => patch(row.key, { ticked }) : undefined}
          onChange={(change) => patch(row.key, change)}
          onRemove={() => onChange(rows.filter((item) => item.key !== row.key))}
        />
      ))}
      <Button
        variant="outline"
        size="sm"
        className="w-fit"
        onClick={() => onChange([...rows, emptyRow(rows)])}
      >
        <Plus />
        Add service
      </Button>
    </>
  );
}
