export function PortLinks({ ports }: { ports: number[] }) {
  if (ports.length === 0) return "—";
  return (
    <div className="flex gap-2">
      {ports.map((port) => (
        <a
          key={port}
          className="underline underline-offset-4 hover:text-muted-foreground"
          href={`http://localhost:${port}`}
          target="_blank"
          rel="noreferrer"
          onClick={(event) => event.stopPropagation()}
        >
          {port}
        </a>
      ))}
    </div>
  );
}
