export function ErrorBanner({ message }: { message: string | undefined }) {
  if (!message) return null;
  return (
    <p
      role="alert"
      className="shrink-0 rounded-lg border border-destructive/50 p-3 text-sm [overflow-wrap:anywhere] whitespace-pre-line"
    >
      {message}
    </p>
  );
}
