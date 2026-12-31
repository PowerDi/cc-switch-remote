import type { PropsWithChildren } from "react";
import { act, cleanup, renderHook } from "@testing-library/react";
import { focusManager, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  useRemotePollingAllowed,
  useRemotePollingOwner,
} from "@/hooks/useRemotePolling";
import { useUsageAutoRefresh } from "@/hooks/useUsageAutoRefresh";
import { useProxyTakeoverStatus } from "@/lib/query/proxy";
import { useUsageSummary } from "@/lib/query/usage";
import type { ManagementTarget } from "@/lib/api/remote";
import { createTestQueryClient } from "../utils/testQueryClient";

const { takeover, summary, scan } = vi.hoisted(() => ({
  takeover: vi.fn(async () => ({})),
  summary: vi.fn(async () => ({})),
  scan: vi.fn(async () => ({ imported: 0, errors: [] })),
}));
vi.mock("@/lib/api/proxy", () => ({
  proxyApi: { getProxyTakeoverStatus: takeover },
}));
vi.mock("@/lib/api/usage", () => ({
  usageApi: { getUsageSummary: summary, syncSessionUsage: scan },
}));

const remote = (id: string): ManagementTarget => ({
  type: "remote",
  profile: {
    id,
    name: id,
    host: `${id}.example.org`,
    port: 22,
    username: "test",
    authMethod: { type: "password" },
    helperPath: "helper",
    createdAt: 1,
    updatedAt: 1,
  },
  secret: { password: "fixture" },
});
const a = remote("a");
const b = remote("b");
const local: ManagementTarget = { type: "local" };
const advance = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

describe("remote management polling", () => {
  let client: ReturnType<typeof createTestQueryClient>;
  function wrapper({ children }: PropsWithChildren) {
    return (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
  }
  beforeEach(() => {
    vi.useFakeTimers();
    focusManager.setFocused(true);
    client = createTestQueryClient();
  });
  afterEach(() => {
    cleanup();
    client.clear();
    focusManager.setFocused(undefined);
    vi.clearAllMocks();
    vi.useRealTimers();
  });

  it("pauses remote status, usage and scans without blocking manual requests, then resumes on interaction", async () => {
    const { result } = renderHook(
      () => {
        useRemotePollingOwner(a, 0);
        const status = useProxyTakeoverStatus(a);
        useUsageSummary(
          { preset: "today" },
          undefined,
          { refetchInterval: 10_000 },
          a,
        );
        useUsageAutoRefresh({
          target: a,
          refreshIntervalMs: 10_000,
          sessionAutoSyncEnabled: true,
          rollingRange: true,
        });
        return status;
      },
      { wrapper },
    );
    await advance(20_000);
    for (const request of [takeover, summary, scan])
      expect(request.mock.calls.length).toBeGreaterThan(1);
    await advance(41_000);
    vi.clearAllMocks();
    await advance(360_000);
    for (const request of [takeover, summary, scan])
      expect(request).not.toHaveBeenCalled();
    await act(async () => {
      await result.current.refetch();
    });
    expect(takeover).toHaveBeenCalledTimes(1);
    expect(takeover).toHaveBeenCalledWith(a);
    act(() => {
      window.dispatchEvent(new Event("keydown"));
    });
    await advance(11_000);
    expect(takeover.mock.calls.length).toBeGreaterThan(1);
    expect(summary).toHaveBeenCalled();
    expect(scan).toHaveBeenCalled();
  });

  it("does not wake the previous target on focus or renew the timer on rerender", async () => {
    const { result, rerender } = renderHook(
      ({ owner, revision }: { owner: ManagementTarget; revision: number }) => {
        useRemotePollingOwner(owner, revision);
        return [
          useRemotePollingAllowed(a),
          useRemotePollingAllowed(b),
          useRemotePollingAllowed(local),
        ];
      },
      { initialProps: { owner: a, revision: 0 } },
    );
    expect(result.current).toEqual([true, false, true]);
    await advance(55_000);
    rerender({ owner: remote("a"), revision: 0 });
    await advance(5_000);
    expect(result.current).toEqual([false, false, true]);
    rerender({ owner: a, revision: 1 });
    expect(result.current).toEqual([true, false, true]);
    rerender({ owner: b, revision: 1 });
    expect(result.current).toEqual([false, true, true]);
    act(() => focusManager.setFocused(false));
    expect(result.current).toEqual([false, false, true]);
    act(() => focusManager.setFocused(true));
    expect(result.current).toEqual([false, true, true]);
    rerender({ owner: local, revision: 1 });
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(result.current).toEqual([false, false, true]);
  });
});
