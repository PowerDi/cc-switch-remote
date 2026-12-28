import { beforeEach, describe, expect, it, vi } from "vitest";

const {
  getModelPricing,
  getModelsDevSyncConfig,
  recordModelsDevSyncResult,
  updateModelPricingBatch,
} = vi.hoisted(() => ({
  getModelPricing: vi.fn(),
  getModelsDevSyncConfig: vi.fn(),
  recordModelsDevSyncResult: vi.fn(),
  updateModelPricingBatch: vi.fn(),
}));

vi.mock("@/lib/api/usage", () => ({
  usageApi: {
    getModelPricing,
    getModelsDevSyncConfig,
    recordModelsDevSyncResult,
    updateModelPricingBatch,
  },
}));

const invokeMock = vi.hoisted(() => vi.fn());

vi.mock("@tauri-apps/api/core", () => ({
  invoke: invokeMock,
}));

import {
  MODELS_DEV_STARTUP_SYNC_INTERVAL_MS,
  modelsDevSyncConfigKey,
  syncModelsDevPricing,
} from "@/lib/modelsDevAutoSync";
import type { ManagementTarget } from "@/lib/api/remote";

const localTarget: ManagementTarget = { type: "local" };
const remoteATarget: ManagementTarget = {
  type: "remote",
  profile: {
    id: "remote-a",
    name: "Remote A",
    host: "remote-a.example.com",
    port: 22,
    username: "root",
    authMethod: { type: "sshAgent" },
    helperPath: "~/.local/bin/cc-switch-remote-helper",
    createdAt: 1,
    updatedAt: 1,
  },
};
const remoteBTarget: ManagementTarget = {
  type: "remote",
  profile: {
    ...remoteATarget.profile,
    id: "remote-b",
    name: "Remote B",
    host: "remote-b.example.com",
  },
};

const state = {
  configPath: "C:/Users/test/.cc-switch/model-pricing.json",
  config: {
    autoSyncEnabled: true,
    includeCommonModels: true,
    selectedModelKeys: ["relay/custom-model"],
    excludedCommonModelKeys: [],
    lastSyncAt: null,
    lastSyncError: null,
  },
};

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((resolvePromise) => {
    resolve = resolvePromise;
  });
  return { promise, resolve };
}

describe("syncModelsDevPricing", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    getModelPricing.mockResolvedValue([]);
    recordModelsDevSyncResult.mockResolvedValue(2);
    updateModelPricingBatch.mockResolvedValue(2);
    invokeMock.mockImplementation(async (command: string) => {
      if (command !== "fetch_models_dev") {
        throw new Error(`Unexpected command: ${command}`);
      }
      return JSON.stringify({
        openai: {
          models: {
            "gpt-5": {
              name: "GPT-5",
              release_date: "2025-08-01",
              cost: { input: 1, output: 2 },
            },
          },
        },
        relay: {
          models: {
            "custom-model": {
              name: "Custom Model",
              release_date: "2025-07-01",
              cost: { input: 0.5, output: 1 },
            },
          },
        },
      });
    });
  });

  it("skips network access when automatic sync is disabled", async () => {
    getModelsDevSyncConfig.mockResolvedValue({
      ...state,
      config: { ...state.config, autoSyncEnabled: false },
    });

    const result = await syncModelsDevPricing(localTarget);

    expect(result.skipped).toBe(true);
    expect(invokeMock).not.toHaveBeenCalled();
    expect(recordModelsDevSyncResult).not.toHaveBeenCalled();
  });

  it("skips startup network access when pricing synced within the interval", async () => {
    // Keep a meaningful margin inside the interval. A 1 ms margin races the
    // async mocked config lookup and makes this test depend on machine load.
    const lastSyncAt =
      Date.now() - MODELS_DEV_STARTUP_SYNC_INTERVAL_MS + 60_000;
    getModelsDevSyncConfig.mockResolvedValue({
      ...state,
      config: { ...state.config, lastSyncAt },
    });

    const result = await syncModelsDevPricing(localTarget);

    expect(result).toEqual({
      skipped: true,
      selected: 0,
      imported: 0,
      changed: 0,
      syncedAt: lastSyncAt,
    });
    expect(invokeMock).not.toHaveBeenCalled();
    expect(recordModelsDevSyncResult).not.toHaveBeenCalled();
  });

  it("imports common and explicitly selected models in one batch", async () => {
    getModelsDevSyncConfig.mockResolvedValue(state);

    const result = await syncModelsDevPricing(localTarget);

    expect(updateModelPricingBatch).toHaveBeenCalledTimes(1);
    expect(updateModelPricingBatch).toHaveBeenCalledWith(
      [
        expect.objectContaining({ modelId: "gpt-5", inputCostPerMillion: "1" }),
        expect.objectContaining({
          modelId: "custom-model",
          inputCostPerMillion: "0.5",
        }),
      ],
      localTarget,
    );
    expect(result).toMatchObject({
      skipped: false,
      selected: 2,
      imported: 2,
      changed: 2,
    });
    expect(recordModelsDevSyncResult).toHaveBeenCalledWith(
      expect.any(Number),
      null,
      localTarget,
    );
    expect(invokeMock).toHaveBeenCalledWith("fetch_models_dev");
    expect(getModelPricing).not.toHaveBeenCalled();
  });

  it("skips a stale successful write rejected by the compatibility recorder", async () => {
    getModelsDevSyncConfig.mockResolvedValue(state);
    recordModelsDevSyncResult.mockResolvedValueOnce(null);
    const result = await syncModelsDevPricing();
    expect(recordModelsDevSyncResult).toHaveBeenCalledWith(
      expect.any(Number),
      null,
      localTarget,
    );
    expect(result).toEqual({
      skipped: false,
      selected: 2,
      imported: 2,
      changed: 2,
      syncedAt: expect.any(Number),
    });
  });

  it("rethrows a failed download after recording the compatibility error", async () => {
    getModelsDevSyncConfig.mockResolvedValue(state);
    invokeMock.mockRejectedValueOnce(new Error("offline"));
    recordModelsDevSyncResult.mockResolvedValueOnce(null);
    await expect(syncModelsDevPricing()).rejects.toThrow("offline");
    expect(recordModelsDevSyncResult).toHaveBeenCalledWith(
      null,
      "offline",
      localTarget,
    );
  });

  it("stops a startup sync when automatic sync is disabled during download", async () => {
    getModelsDevSyncConfig.mockResolvedValueOnce(state).mockResolvedValueOnce({
      ...state,
      config: { ...state.config, autoSyncEnabled: false, lastSyncAt: 123 },
    });

    const result = await syncModelsDevPricing(localTarget);

    expect(result).toEqual({
      skipped: true,
      selected: 0,
      imported: 0,
      changed: 0,
      syncedAt: 123,
    });
    expect(recordModelsDevSyncResult).not.toHaveBeenCalled();
  });

  it("uses the latest model selection after the download completes", async () => {
    getModelsDevSyncConfig.mockResolvedValueOnce(state).mockResolvedValueOnce({
      ...state,
      config: {
        ...state.config,
        includeCommonModels: false,
        selectedModelKeys: ["relay/custom-model"],
      },
    });

    await syncModelsDevPricing(localTarget);

    expect(updateModelPricingBatch).toHaveBeenCalledWith(
      [expect.objectContaining({ modelId: "custom-model" })],
      localTarget,
    );
  });

  it("uses the latest selection for a forced sync even when automatic sync is disabled", async () => {
    getModelsDevSyncConfig.mockResolvedValueOnce({
      ...state,
      config: {
        ...state.config,
        autoSyncEnabled: false,
        includeCommonModels: false,
        selectedModelKeys: ["relay/custom-model"],
        lastSyncAt: Date.now(),
      },
    });

    const result = await syncModelsDevPricing(localTarget, state, true);

    expect(result.skipped).toBe(false);
    expect(updateModelPricingBatch).toHaveBeenCalledWith(
      [expect.objectContaining({ modelId: "custom-model" })],
      localTarget,
    );
  });

  it("persists the last error without replacing the previous success time", async () => {
    const previous = { ...state, config: { ...state.config, lastSyncAt: 123 } };
    getModelsDevSyncConfig.mockResolvedValue(previous);
    invokeMock.mockRejectedValueOnce(new Error("offline"));

    await expect(syncModelsDevPricing(localTarget)).rejects.toThrow("offline");
    expect(recordModelsDevSyncResult).toHaveBeenCalledWith(
      null,
      "offline",
      localTarget,
    );
  });

  it("scopes persisted sync state by management target", () => {
    expect(modelsDevSyncConfigKey(localTarget)).toEqual([
      "models-dev-sync-config",
      "local",
    ]);
    expect(modelsDevSyncConfigKey(remoteATarget)).toEqual([
      "models-dev-sync-config",
      "remote:remote-a",
    ]);
    expect(modelsDevSyncConfigKey(remoteBTarget)).toEqual([
      "models-dev-sync-config",
      "remote:remote-b",
    ]);
  });

  it("keeps an in-flight sync bound to the remote host that started it", async () => {
    const response = deferred<string>();
    getModelsDevSyncConfig.mockResolvedValue(state);
    invokeMock.mockReturnValueOnce(response.promise);

    let selectedTarget = remoteATarget;
    const sync = syncModelsDevPricing(selectedTarget);
    await vi.waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("fetch_models_dev"),
    );

    selectedTarget = remoteBTarget;
    response.resolve(
      JSON.stringify({
        relay: {
          models: {
            "custom-model": {
              name: "Custom Model",
              release_date: "2025-07-01",
              cost: { input: 0.5, output: 1 },
            },
          },
        },
      }),
    );
    await sync;

    expect(selectedTarget).toBe(remoteBTarget);
    expect(getModelsDevSyncConfig).toHaveBeenCalledTimes(2);
    expect(getModelsDevSyncConfig).toHaveBeenNthCalledWith(1, remoteATarget);
    expect(getModelsDevSyncConfig).toHaveBeenNthCalledWith(2, remoteATarget);
    expect(updateModelPricingBatch).toHaveBeenCalledWith(
      [expect.objectContaining({ modelId: "custom-model" })],
      remoteATarget,
    );
    expect(recordModelsDevSyncResult).toHaveBeenCalledWith(
      expect.any(Number),
      null,
      remoteATarget,
    );
    expect(updateModelPricingBatch).not.toHaveBeenCalledWith(
      expect.anything(),
      remoteBTarget,
    );
  });
});
