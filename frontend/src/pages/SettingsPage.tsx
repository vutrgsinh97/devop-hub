import { useId } from "react";
import { PageHeading } from "@/components/PageHeading";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { DATA_FOLDER, servicePort, versionLabel } from "@/appInfo";
import type { ServiceInfo } from "@/types";
import { usePalette, type Palette } from "@/usePalette";

/** `info` is undefined until the service has answered once. */
export function SettingsPage({ info }: { info: ServiceInfo | undefined }) {
  const paletteId = useId();
  const [palette, setPalette] = usePalette();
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
      <Card className="max-w-2xl shrink-0">
        <CardContent className="grid items-center gap-1 sm:grid-cols-[10rem_1fr]">
          <Label htmlFor={paletteId} className="text-muted-foreground">
            Theme
          </Label>
          <Select value={palette} onValueChange={(value) => setPalette(value as Palette)}>
            <SelectTrigger id={paletteId} className="w-40">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="frost">Frost</SelectItem>
              <SelectItem value="tempest">Tempest</SelectItem>
            </SelectContent>
          </Select>
        </CardContent>
      </Card>
    </>
  );
}
