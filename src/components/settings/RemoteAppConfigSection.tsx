import { useEffect, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import type { ManagementTarget } from "@/lib/api/remote";
import type { Settings } from "@/types";
import type {
  SettingsFormState,
  ResolvedDirectories,
} from "@/hooks/useSettings";
import {
  directoryFieldForApp,
  type DirectoryAppId,
} from "@/config/directoryApps";
import { useTargetCapability } from "@/hooks/useTargetCapability";
import { getManagementTargetKey } from "@/lib/managementTarget";
import {
  AppConfigSection,
  REMOTE_DIRECTORY_APPS,
} from "./sections/AppConfigSection";

/** Reuse the local module; directory changes are saved by the remote settings service. */
export function RemoteAppConfigSection({
  settings,
  target,
  isSaving,
  onSave,
}: {
  settings: Settings;
  target: Extract<ManagementTarget, { type: "remote" }>;
  isSaving: boolean;
  onSave: (updates: Partial<Settings>) => Promise<boolean>;
}) {
  const queryClient = useQueryClient();
  const ompSupported = useTargetCapability(target, "omp");
  const [draft, setDraft] = useState(settings);
  useEffect(() => setDraft(settings), [settings]);
  const supportedApps = REMOTE_DIRECTORY_APPS.filter(
    (app) => app !== "omp" || ompSupported,
  );
  const changeDirectory = (app: DirectoryAppId, value?: string) => {
    setDraft((previous) => ({
      ...previous,
      [directoryFieldForApp(app, draft)]: value,
    }));
  };
  const saveDirectories = async (updates: Partial<Settings>) => {
    if (!(await onSave(updates))) return;
    const targetKey = getManagementTargetKey(target);
    await queryClient.invalidateQueries({
      predicate: (query) => query.queryKey.includes(targetKey),
    });
  };
  const resolvedDirs = Object.fromEntries(
    ["appConfig", ...REMOTE_DIRECTORY_APPS].map((app) => [app, ""]),
  ) as unknown as ResolvedDirectories;
  return (
    <AppConfigSection
      target={target}
      supportedApps={supportedApps}
      settings={draft as SettingsFormState}
      savedSettings={settings}
      resolvedDirs={resolvedDirs}
      isSaving={isSaving}
      onAutoSave={(updates) => onSave(updates as Partial<Settings>)}
      onDirectoryChange={changeDirectory}
      onResetDirectory={async (app) => {
        if (await onSave({ [directoryFieldForApp(app, draft)]: undefined }))
          changeDirectory(app, undefined);
      }}
      onSaveDirectories={async () =>
        saveDirectories(
          Object.fromEntries(
            supportedApps.map((app) => {
              const field = directoryFieldForApp(app, draft);
              const value = draft[field];
              return [
                field,
                typeof value === "string" && value.trim()
                  ? value.trim()
                  : undefined,
              ];
            }),
          ),
        )
      }
    />
  );
}
