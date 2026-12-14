import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  render,
  renderHook,
  screen,
  waitFor,
} from "@testing-library/react";
import { useManagedAuth } from "@/components/providers/forms/hooks/useManagedAuth";
import userEvent from "@testing-library/user-event";
import type { PropsWithChildren } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { RemoteSettingsPage } from "@/components/settings/RemoteSettingsPage";
import {
  authApi,
  remoteApi,
  settingsApi,
  type ManagedAuthProvider,
  type RemoteHostProfile,
} from "@/lib/api";
import type { Settings } from "@/types";

const profile: RemoteHostProfile = {
  id: "logout-host",
  name: "Logout Host",
  host: "192.0.2.44",
  port: 22,
  username: "alice",
  authMethod: { type: "password" },
  helperPath: "~/.local/bin/cc-switch-remote-helper",
  createdAt: 1,
  updatedAt: 1,
};

const settings = {
  showInTray: true,
  minimizeToTrayOnClose: true,
  useAppWindowControls: false,
  enableClaudePluginIntegration: false,
  skipClaudeOnboarding: false,
  launchOnStartup: false,
  silentStartup: false,
  enableLocalProxy: false,
} as Settings;

function wrapper(queryClient: QueryClient) {
  return ({ children }: PropsWithChildren) => (
    <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  );
}

describe("remote managed-auth logout busy wiring", () => {
  beforeEach(() => {
    vi.spyOn(remoteApi, "checkHealth").mockResolvedValue({
      reachable: true,
      helperInstalled: true,
      helperVersion: "3.19.2",
      platform: "linux",
      capabilities: ["settings", "auth"],
    });
    vi.spyOn(remoteApi, "getSettings").mockResolvedValue(settings);
    const quota = {
      entitlement: 100,
      remaining: 80,
      percent_remaining: 80,
      unlimited: false,
    };
    vi.spyOn(remoteApi, "fetchCopilotUsage").mockResolvedValue({
      copilot_plan: "individual",
      quota_reset_date: "2026-01-01",
      quota_snapshots: {
        chat: quota,
        completions: quota,
        premium_interactions: quota,
      },
    });
    vi.spyOn(remoteApi, "getInstalledSkills").mockResolvedValue([]);
    vi.spyOn(settingsApi, "openExternal").mockResolvedValue(undefined);
    vi.spyOn(authApi, "authGetStatus").mockImplementation(
      async (provider: ManagedAuthProvider) => ({
        provider,
        authenticated: provider === "github_copilot",
        default_account_id:
          provider === "github_copilot" ? "copilot-account-a" : null,
        accounts:
          provider === "github_copilot"
            ? [
                {
                  id: "copilot-account-a",
                  provider,
                  login: "a@example.com",
                  avatar_url: null,
                  authenticated_at: 1,
                  is_default: true,
                  github_domain: "github.com",
                  requires_reauth: false,
                },
                {
                  id: "copilot-account-b",
                  provider,
                  login: "b@example.com",
                  avatar_url: null,
                  authenticated_at: 2,
                  is_default: false,
                  github_domain: "github.com",
                  requires_reauth: false,
                },
              ]
            : [],
      }),
    );
  });

  it.each(["switch", "remove", "logout"] as const)(
    "resets only affected remote quotas after %s succeeds",
    async (operation) => {
      const client = new QueryClient({
        defaultOptions: { queries: { retry: false } },
      });
      const target = {
        type: "remote" as const,
        profile,
        secret: { password: "secret" },
      };
      const setDefault = vi
        .spyOn(authApi, "authSetDefaultAccount")
        .mockResolvedValue(undefined);
      const remove = vi
        .spyOn(authApi, "authRemoveAccount")
        .mockResolvedValue(undefined);
      const logout = vi
        .spyOn(authApi, "authLogout")
        .mockResolvedValue(undefined);
      const quota = (account: string, host = "remote:logout-host") =>
        ["copilot", "quota", host, account] as const;
      const first = "copilot-account-a";
      const second = "copilot-account-b";
      const local = quota(first, "local");
      const other = quota(first, "remote:other");
      for (const key of [
        quota("default"),
        quota(first),
        quota(second),
        local,
        other,
      ]) {
        client.setQueryData(key, "cached");
      }
      const { result } = renderHook(
        () => useManagedAuth("github_copilot", undefined, target),
        { wrapper: wrapper(client) },
      );
      await waitFor(() => expect(result.current.isStatusSuccess).toBe(true));
      act(() => {
        if (operation === "switch") result.current.setDefaultAccount(second);
        else if (operation === "remove") result.current.removeAccount(first);
        else result.current.logout();
      });
      await waitFor(() =>
        expect(client.getQueryData(quota("default"))).toBeUndefined(),
      );
      if (operation === "switch") {
        expect(setDefault).toHaveBeenCalledWith(
          "github_copilot",
          second,
          target,
        );
      } else if (operation === "remove") {
        expect(remove).toHaveBeenCalledWith("github_copilot", first, target);
      } else {
        expect(logout).toHaveBeenCalledWith("github_copilot", target);
      }
      expect(client.getQueryData(quota(first))).toBe(
        operation === "switch" ? "cached" : undefined,
      );
      expect(client.getQueryData(quota(second))).toBe(
        operation === "logout" ? undefined : "cached",
      );
      expect(client.getQueryData(local)).toBe("cached");
      expect(client.getQueryData(other)).toBe("cached");
    },
  );

  it("locks the page through the real hook, section, and Auth Center while an account removal is pending", async () => {
    let resolveRemove!: () => void;
    const removeAccount = vi
      .spyOn(authApi, "authRemoveAccount")
      .mockImplementation(
        () =>
          new Promise<void>((resolve) => {
            resolveRemove = resolve;
          }),
      );
    const onInteractionBlockedChange = vi.fn();
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const Wrapper = wrapper(queryClient);
    const user = userEvent.setup();

    render(
      <Wrapper>
        <RemoteSettingsPage
          open
          onOpenChange={vi.fn()}
          defaultTab="auth"
          onInteractionBlockedChange={onInteractionBlockedChange}
          target={{
            type: "remote",
            profile,
            secret: { password: "secret" },
          }}
        />
      </Wrapper>,
    );

    // 上游 v4.0.21（ee83fd89）去掉了账号组标题行的「删除全部账号」，
    // 认证中心只能逐个删账号：每行账号的 ⋯ 菜单 →「删除账号…」→ 确认框。
    const rowMenuTrigger = await screen.findByRole("button", {
      name: /a@example\.com 的更多操作/,
    });
    await waitFor(() =>
      expect(onInteractionBlockedChange).toHaveBeenLastCalledWith(false),
    );
    await waitFor(() =>
      expect(remoteApi.fetchCopilotUsage).toHaveBeenCalledWith(
        profile,
        "copilot-account-a",
        { password: "secret" },
      ),
    );
    await user.click(rowMenuTrigger);
    await user.click(await screen.findByRole("menuitem", { name: /删除账号/ }));
    await user.click(await screen.findByRole("button", { name: /^删除账号$/ }));

    await waitFor(() =>
      expect(removeAccount).toHaveBeenCalledWith(
        "github_copilot",
        "copilot-account-a",
        { type: "remote", profile, secret: { password: "secret" } },
      ),
    );
    await waitFor(() =>
      expect(onInteractionBlockedChange).toHaveBeenLastCalledWith(true),
    );
    // 删除进行中：其他账号行的删除同样被锁住
    await user.click(
      screen.getByRole("button", { name: /b@example\.com 的更多操作/ }),
    );
    expect(
      await screen.findByRole("menuitem", { name: /删除账号/ }),
    ).toHaveAttribute("aria-disabled", "true");

    resolveRemove();
    await waitFor(() =>
      expect(onInteractionBlockedChange).toHaveBeenLastCalledWith(false),
    );
  });
});
