export function FormError({ id, message }: { id?: string; message: string | undefined }) {
  if (!message) return null;
  return (
    <p id={id} role="alert" className="min-w-0 text-sm [overflow-wrap:anywhere] whitespace-pre-line text-destructive">
      {message}
    </p>
  );
}
