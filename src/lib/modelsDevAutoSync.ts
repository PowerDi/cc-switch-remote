import { queryOptions } from "@tanstack/react-query";
import { usageApi } from "@/lib/api/usage";
import type { ManagementTarget } from "@/lib/api/remote";
import {
  LOCAL_MANAGEMENT_TARGET,
  getManagementTargetKey,
} from "@/lib/managementTarget";
import { fetchModelInfoDev } from "@/lib/modelInfoDev";
import { fetchModelsDev } from "@/lib/modelsDev";
import {
  DEFAULT_MODEL_CATALOG_SOURCE,
  normalizeModelCatalogSource,
  type ModelCatalogSource,
  type ModelPricing,
  type ModelsDevSyncState,
} from "@/types/usage";
import {
  flattenModelInfoModels,
  flattenModels,
  resolveModelsDevSelection,
  toModelPricing,
  type ModelsDevEntry,
} from "@/lib/modelsDevPricing";

export interface ModelsDevSyncResult {
  skipped: boolean;
  selected: number;
  imported: number;
  changed: number;
  syncedAt: number | null;
}

export function modelsDevSyncConfigKey(
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
) {
  return ["models-dev-sync-config", getManagementTargetKey(target)] as const;
}

export const MODELS_DEV_SYNC_CONFIG_QUERY_KEY = modelsDevSyncConfigKey();

export const pricingSyncConfigQueryOptions = queryOptions({
  queryKey: MODELS_DEV_SYNC_CONFIG_QUERY_KEY,
  queryFn: () => usageApi.getModelsDevSyncConfig(LOCAL_MANAGEMENT_TARGET),
  staleTime: Number.POSITIVE_INFINITY,
  // Provider forms read the cached source config without subscribing. Keep it
  // alive during long dialogs so the selected catalog cannot disappear mid-edit.
  gcTime: Number.POSITIVE_INFINITY,
});

export const MODELS_DEV_STARTUP_SYNC_INTERVAL_MS = 6 * 60 * 60 * 1000;

let lastStartupSyncSource: ModelCatalogSource = DEFAULT_MODEL_CATALOG_SOURCE;

export function getLastPricingSyncSource(): ModelCatalogSource {
  return lastStartupSyncSource;
}

const errorMessage = (error: unknown) =>
  error instanceof Error ? error.message : String(error);

function skippedSync(syncedAt: number | null): ModelsDevSyncResult {
  return { skipped: true, selected: 0, imported: 0, changed: 0, syncedAt };
}

/** Convert provider-catalog entries to persisted prices, retaining unpublished cache rates. */
export async function resolveEntryPricing(
  entries: ModelsDevEntry[],
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
): Promise<ModelPricing[]> {
  const hasUnpublishedPrice = entries.some(
    (entry) => entry.cacheRead === null || entry.cacheWrite === null,
  );
  return toModelPricing(
    entries,
    hasUnpublishedPrice ? await usageApi.getModelPricing(target) : [],
  );
}

export async function syncModelsDevPricing(
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
  state?: ModelsDevSyncState,
  force = false,
  options?: { onSourceResolved?: (source: ModelCatalogSource) => void },
): Promise<ModelsDevSyncResult> {
  const initialState = state ?? (await usageApi.getModelsDevSyncConfig(target));
  const requestedSource = normalizeModelCatalogSource(
    initialState.config.source,
  );
  options?.onSourceResolved?.(requestedSource);
  const recentlySynced =
    initialState.config.lastSyncAt !== null &&
    Date.now() - initialState.config.lastSyncAt <
      MODELS_DEV_STARTUP_SYNC_INTERVAL_MS;
  if (!force && (!initialState.config.autoSyncEnabled || recentlySynced)) {
    return skippedSync(initialState.config.lastSyncAt);
  }

  try {
    const entries =
      requestedSource === "modelinfo.dev"
        ? flattenModelInfoModels(await fetchModelInfoDev())
        : flattenModels(await fetchModelsDev());
    const latestState = await usageApi.getModelsDevSyncConfig(target);
    const latestSource = normalizeModelCatalogSource(latestState.config.source);
    if (
      latestSource !== requestedSource ||
      (!force && !latestState.config.autoSyncEnabled)
    ) {
      return skippedSync(latestState.config.lastSyncAt);
    }
    const selectedEntries = resolveModelsDevSelection(
      entries,
      latestState.config,
      requestedSource,
    );
    const pricing = await resolveEntryPricing(selectedEntries, target);
    const syncedAt = Date.now();

    let changed: number;
    if (target.type === "remote") {
      changed = pricing.length
        ? await usageApi.updateModelPricingBatch(pricing, target)
        : 0;
      await usageApi.recordModelsDevSyncResult(syncedAt, null, target);
    } else if (
      typeof usageApi.recordModelsDevCatalogSyncResult === "function"
    ) {
      // Local updates are committed atomically with the source check by the shared
      // model-pricing service, so an obsolete catalog cannot overwrite current prices.
      const committed = await usageApi.recordModelsDevCatalogSyncResult(
        requestedSource,
        force,
        { status: "success", syncedAt, entries: pricing },
      );
      if (committed === null) return skippedSync(null);
      changed = committed;
    } else {
      changed = pricing.length
        ? await usageApi.updateModelPricingBatch(pricing, target)
        : 0;
      await usageApi.recordModelsDevSyncResult(syncedAt, null, target);
    }

    return {
      skipped: false,
      selected: selectedEntries.length,
      imported: pricing.length,
      changed,
      syncedAt,
    };
  } catch (error) {
    const latestState = await usageApi
      .getModelsDevSyncConfig(target)
      .catch(() => null);
    if (
      latestState &&
      normalizeModelCatalogSource(latestState.config.source) !== requestedSource
    ) {
      return skippedSync(latestState.config.lastSyncAt);
    }
    try {
      if (target.type === "remote") {
        await usageApi.recordModelsDevSyncResult(
          null,
          errorMessage(error),
          target,
        );
      } else if (
        typeof usageApi.recordModelsDevCatalogSyncResult === "function"
      ) {
        await usageApi.recordModelsDevCatalogSyncResult(
          requestedSource,
          force,
          { status: "failure", error: errorMessage(error) },
        );
      } else {
        await usageApi.recordModelsDevSyncResult(
          null,
          errorMessage(error),
          target,
        );
      }
    } catch (saveError) {
      console.warn(
        `[${requestedSource}] Failed to persist automatic sync error`,
        saveError,
      );
    }
    throw error;
  }
}

let startupSync: Promise<ModelsDevSyncResult> | null = null;

/** Run once per renderer and at most once per interval across WebView rebuilds. */
export function syncModelsDevPricingOnStartup(): Promise<ModelsDevSyncResult> {
  if (!startupSync) {
    lastStartupSyncSource = DEFAULT_MODEL_CATALOG_SOURCE;
    startupSync = syncModelsDevPricing(
      LOCAL_MANAGEMENT_TARGET,
      undefined,
      false,
      {
        onSourceResolved: (source) => {
          lastStartupSyncSource = source;
        },
      },
    );
  }
  return startupSync;
}
