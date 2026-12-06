import { PageHeading } from "@/components/PageHeading";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { APP_VERSION, DATA_FOLDER, SERVICE_PORT } from "@/appInfo";

const rows = [
  { label: "Version", value: APP_VERSION },
  { label: "Port", value: String(SERVICE_PORT) },
  { label: "Data folder", value: DATA_FOLDER },
];

export function SettingsPage() {
  return (
    <>
      <PageHeading title="Settings" description="How the background service is set up." />
      <Card className="max-w-2xl shrink-0">
        <CardHeader>
          <CardTitle>Background service</CardTitle>
          <CardDescription>Read-only in this version.</CardDescription>
        </CardHeader>
        <CardContent>
          <dl className="divide-y">
            {rows.map((row) => (
              <div key={row.label} className="grid gap-1 py-3 sm:grid-cols-[10rem_1fr]">
                <dt className="text-muted-foreground">{row.label}</dt>
                <dd className="font-mono break-all">{row.value}</dd>
              </div>
            ))}
          </dl>
        </CardContent>
      </Card>
    </>
  );
}
