import { RefreshCw } from "lucide-react";
import { useState } from "react";
import { toast } from "sonner";
import { SettingGroup, SettingRow } from "@/components/settings/SettingRow";
import { saveSettingsPatch } from "@/components/settings/settingsErrors";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/misc";
import { Switch } from "@/components/ui/switch";
import { api } from "@/lib/api";
import { relativeTimeLong } from "@/lib/format";
import { lastChecked, updateCount } from "@/lib/toolVersions";
import type { Settings } from "@/lib/types";
import { errorMessage } from "@/lib/utils";
import { useApp } from "@/store/app";

/** The header rows of Settings → Providers: checking for new versions of the agent tools, and updating them by themselves. */
export function ToolUpdates({ settings }: { settings: Settings }) {
  const providers = useApp((s) => s.providers);
  const [checking, setChecking] = useState(false);
  const checkedAt = lastChecked(providers);

  const check = async () => {
    setChecking(true);
    try {
      const list = await api.checkToolUpdates();
      useApp.getState().setProviders(list);
      const n = updateCount(list);
      if (n === 0) toast.success("Everything is up to date");
      else toast.info(n === 1 ? "1 update available" : `${n} updates available`);
    } catch (e) {
      toast.error("Couldn't check for updates", { description: errorMessage(e) });
    } finally {
      setChecking(false);
    }
  };

  return (
    <SettingGroup>
      <SettingRow
        title="Check for updates"
        description={checkedAt ? `Last checked ${relativeTimeLong(checkedAt)}.` : "Not checked yet."}
      >
        <Button size="sm" variant="secondary" onClick={check} disabled={checking}>
          {checking ? <Spinner /> : <RefreshCw />} {checking ? "Checking…" : "Check now"}
        </Button>
      </SettingRow>
      <SettingRow
        title="Update automatically"
        htmlFor="t-auto"
        description="Installs new versions while no agent is mid-turn, and rolls back one that doesn't start."
      >
        <Switch
          id="t-auto"
          checked={settings.autoUpdateTools}
          onCheckedChange={(v) =>
            void saveSettingsPatch({ autoUpdateTools: v }, (message) =>
              toast.error("Couldn't save settings", { description: message }),
            )
          }
        />
      </SettingRow>
    </SettingGroup>
  );
}
