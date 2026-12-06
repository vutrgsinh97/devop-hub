import { PageHeading } from "@/components/PageHeading";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { DATA_FOLDER, servicePort, versionLabel } from "@/appInfo";
import type { ServiceInfo } from "@/types";

/** `info` is undefined until the service has answered once. */
export function SettingsPage({ info }: { info: ServiceInfo | undefined }) {
  const rows = [
    { label: "Version", value: versionLabel(info) },
    { label: "Port", value: servicePort(info) },
    { label: "Data folder", value: info?.dataDir ?? DATA_FOLDER },
  ];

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
