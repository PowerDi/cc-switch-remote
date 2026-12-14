import type { ReactNode } from "react";
import { act, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it } from "vitest";
import { useAccountQuotaPlans, useQuotaPlan } from "@/lib/query/accountPlans";

function setup() {
  const client = new QueryClient();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  return { client, wrapper };
}

describe("useAccountQuotaPlans", () => {
  it("reads each account's plan from its quota cache", () => {
    const { client, wrapper } = setup();
    const { result } = renderHook(
      () => useAccountQuotaPlans("codex_oauth", ["a", "b"]),
      { wrapper },
    );
    act(() => {
      client.setQueryData(
        ["codex_oauth", "quota", "remote:server-a", "a", "connection", 1],
        { success: true, planName: "Remote" },
      );
    });
    expect(result.current).toEqual({});

    act(() => {
      client.setQueryData(["codex_oauth", "quota", "local", "a"], {
        success: true,
        planName: "Pro 200",
      });
      client.setQueryData(["codex_oauth", "quota", "local", "b"], {
        success: true,
      });
    });
    expect(result.current).toEqual({ a: "Pro 200" });
  });

  it("keeps the same account identifier isolated when the selected host changes", () => {
    const { client, wrapper } = setup();
    const remote = {
      type: "remote",
      profile: {
        id: "server-a",
        name: "A",
        host: "example.test",
        port: 22,
        username: "tester",
        authMethod: { type: "sshAgent" },
        helperPath: "helper",
        createdAt: 1,
        updatedAt: 1,
      },
    } as const;
    client.setQueryData(["copilot", "quota", "local", "a"], {
      planName: "Desktop",
    });
    client.setQueryData(["copilot", "quota", "remote:server-a", "a"], {
      success: false,
    });
    const { result, rerender } = renderHook(
      (local: boolean) =>
        useAccountQuotaPlans(
          "copilot",
          ["a"],
          undefined,
          local ? undefined : remote,
        ),
      { wrapper, initialProps: true },
    );
    expect(result.current).toEqual({ a: "Desktop" });
    rerender(false);
    expect(result.current).toEqual({});
    act(() => {
      client.setQueryData(["copilot", "quota", "remote:server-a", "a"], {
        planName: "Server",
      });
    });
    expect(result.current).toEqual({ a: "Server" });
  });

  it("keeps the last plan when a refresh fails", () => {
    const { client, wrapper } = setup();
    const { result } = renderHook(
      () => useAccountQuotaPlans("xai_oauth", ["a"]),
      { wrapper },
    );
    act(() => {
      client.setQueryData(["xai_oauth", "quota", "local", "a"], {
        success: true,
        planName: "SuperGrok",
      });
    });
    act(() => {
      client.setQueryData(["xai_oauth", "quota", "local", "a"], {
        success: false,
      });
    });
    expect(result.current).toEqual({ a: "SuperGrok" });

    // 查成功但没带套餐：不再显示旧的
    act(() => {
      client.setQueryData(["xai_oauth", "quota", "local", "a"], {
        success: true,
      });
    });
    expect(result.current).toEqual({});
  });

  it("uses the picker for services with their own shape", () => {
    const { client, wrapper } = setup();
    client.setQueryData(["copilot", "quota", "local", "a"], {
      success: true,
      plan: "Max",
    });
    const { result } = renderHook(
      () =>
        useAccountQuotaPlans(
          "copilot",
          ["a"],
          (data) => (data as { plan: string | null }).plan,
        ),
      { wrapper },
    );
    expect(result.current).toEqual({ a: "Max" });
  });

  it("clears the displayed plan when the quota query is reset while keeping last plan on failure", () => {
    const { client, wrapper } = setup();
    client.setQueryData(["codex_oauth", "quota", "local", "default"], {
      success: true,
      planName: "Pro",
    });
    const { result } = renderHook(
      () => useQuotaPlan(["codex_oauth", "quota", "local", "default"]),
      { wrapper },
    );
    expect(result.current).toBe("Pro");

    act(() => {
      client.setQueryData(["codex_oauth", "quota", "local", "default"], {
        success: false,
      });
    });
    expect(result.current).toBe("Pro");

    act(() => {
      void client.resetQueries({
        queryKey: ["codex_oauth", "quota", "local", "default"],
      });
    });
    expect(result.current).toBeNull();
  });
});
