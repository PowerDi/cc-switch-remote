import { renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ManagementTarget } from "@/lib/api";
import { useManagedAccountUsers } from "./useManagedAccountUsers";

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { providersApi } from "@/lib/api/providers";
import type { ReactNode } from "react";

function setup() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
}
describe("managed account users target routing", () => {
  beforeEach(() => vi.restoreAllMocks());
  it("loads provider bindings only for the selected remote target", () => {
    const target: ManagementTarget = {
      type: "remote",
      profile: {
        id: "host",
        host: "example.test",
        port: 22,
        username: "user",
        name: "Host",
        authMethod: { type: "sshAgent" },
        helperPath: "helper",
        createdAt: 1,
        updatedAt: 1,
      },
      secret: { password: "remote-secret" },
    };

    const getState = vi
      .spyOn(providersApi, "getState")
      .mockResolvedValue({ providers: {}, currentProviderId: "" });
    const local = vi.spyOn(providersApi, "getAll");
    renderHook(() => useManagedAccountUsers("codex_oauth", null, target), {
      wrapper: setup(),
    });
    expect(getState.mock.calls).toEqual([
      ["codex", target],
      ["claude", target],
    ]);
    expect(local).not.toHaveBeenCalled();
  });
  it("retains local providers including Claude Desktop and the native Antigravity account", () => {
    const local = vi.spyOn(providersApi, "getAll").mockResolvedValue({});
    vi.spyOn(providersApi, "getCurrent").mockResolvedValue("");
    const { rerender } = renderHook(
      (provider: "codex_oauth" | "agy_oauth") =>
        useManagedAccountUsers(provider, null),
      {
        initialProps: "codex_oauth" as "codex_oauth" | "agy_oauth",
        wrapper: setup(),
      },
    );
    expect(local.mock.calls.map(([app]) => app)).toEqual([
      "codex",
      "claude",
      "claude-desktop",
    ]);
    rerender("agy_oauth");
    expect(local).toHaveBeenCalledWith("agy", { type: "local" });
  });
});
