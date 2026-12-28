import { fireEvent, screen, waitFor } from "@testing-library/react";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import { renderWithQueryClient } from "../utils/testQueryClient";
import { AddProviderDialog } from "@/components/providers/AddProviderDialog";
import { EditProviderDialog } from "@/components/providers/EditProviderDialog";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
import {
  providersApi,
  remoteApi,
  authApi,
  type ManagementTarget,
} from "@/lib/api";
import type { ReactNode } from "react";
vi.mock("@/components/common/FullScreenPanel", () => ({
  FullScreenPanel: ({
    isOpen,
    children,
    footer,
  }: {
    isOpen: boolean;
    children: ReactNode;
    footer: ReactNode;
  }) =>
    isOpen ? (
      <>
        {children}
        {footer}
      </>
    ) : null,
}));
vi.mock("@/components/JsonEditor", () => ({
  default: ({ value, readOnly }: { value: string; readOnly: boolean }) => (
    <textarea
      data-testid="preview"
      readOnly={readOnly}
      value={value}
      onChange={() => {}}
    />
  ),
}));
const target: ManagementTarget = {
  type: "remote",
  profile: {
    id: "fixture",
    name: "fixture",
    host: "fixture.invalid",
    port: 22,
    username: "tester",
    authMethod: { type: "password" },
    helperPath: "/tmp/test-helper",
    createdAt: 1,
    updatedAt: 1,
  },
  secret: { password: "fixture" },
};
const common = { open: true, target, onSubmit: vi.fn(), onOpenChange: vi.fn() };
const url = "https://fixture.invalid/v1";
const nextUrl = "https://next.invalid/v2";
const env = { GEMINI_API_KEY: "[redacted]", GOOGLE_GEMINI_BASE_URL: url };
const row = {
  id: "fixture",
  name: "Fixture",
  category: "custom" as const,
  settingsConfig: { env, config: {} },
};
beforeEach(() => {
  vi.clearAllMocks();
  vi.spyOn(remoteApi, "checkHealth").mockResolvedValue({
    reachable: true,
    helperInstalled: true,
    capabilities: ["provider-config-v4", "provider-editor", "auth"],
  });
  vi.spyOn(remoteApi, "getProviderState").mockResolvedValue({
    providers: {},
    currentProviderId: "",
  });
  vi.spyOn(remoteApi, "getProviderEditorView").mockImplementation(
    async (_profile, _app, settings) => ({
      settings: {
        ...settings,
        liveConfig: {
          plugins: { hidden: true },
          gateway: { apiKey: "[redacted]", url },
        },
      },
      inactive: [],
    }),
  );
  vi.spyOn(authApi, "authGetStatus");
  vi.spyOn(providersApi, "getZCodeLiveProviderIds").mockResolvedValue([
    "fixture",
  ]);
  vi.spyOn(providersApi, "getCurrent").mockResolvedValue("");
});
afterEach(() => vi.restoreAllMocks());
it("blocks all nine forms on an old helper", async () => {
  vi.mocked(remoteApi.checkHealth).mockResolvedValue({
    reachable: true,
    helperInstalled: true,
    capabilities: ["provider-editor"],
  });
  renderWithQueryClient(
    <>
      {(
        [
          "agy",
          "kimi",
          "claude-desktop",
          "copilot",
          "workbuddy",
          "codebuddy",
          "zcode",
          "qoder",
          "dsh",
        ] as const
      ).map((appId) => (
        <ProviderForm
          appId={appId}
          key={appId}
          target={target}
          onSubmit={vi.fn()}
          onCancel={vi.fn()}
          submitLabel="save"
        />
      ))}
    </>,
  );
  await waitFor(() =>
    expect(remoteApi.checkHealth).toHaveBeenCalledWith(
      target.profile,
      target.secret,
      false,
    ),
  );
  await waitFor(() => expect(screen.getAllByRole("status")).toHaveLength(9));
  expect(document.querySelector("form")).toBeNull();
  expect(remoteApi.getProviderEditorView).not.toHaveBeenCalled();
});
it("projects agy edits on the selected host and keeps the draft on save failure", async () => {
  const save = vi
    .fn()
    .mockRejectedValueOnce(new Error("fixture failure"))
    .mockResolvedValue(undefined);
  renderWithQueryClient(
    <EditProviderDialog
      {...common}
      appId="agy"
      provider={row}
      onSubmit={save}
    />,
  );
  const endpoint = await screen.findByDisplayValue(url);
  expect(remoteApi.getProviderEditorView).toHaveBeenCalledWith(
    target.profile,
    "agy",
    row.settingsConfig,
    "custom",
    row.id,
    target.secret,
    undefined,
  );
  expect(screen.getByTestId("preview")).toHaveAttribute("readonly");
  expect(
    (screen.getByTestId("preview") as HTMLTextAreaElement).value,
  ).not.toMatch(/plugins|redacted/);
  fireEvent.change(endpoint, { target: { value: nextUrl } });
  await waitFor(() =>
    expect(remoteApi.getProviderEditorView).toHaveBeenCalledWith(
      target.profile,
      "agy",
      expect.objectContaining({
        env: { ...env, GOOGLE_GEMINI_BASE_URL: nextUrl },
      }),
      "custom",
      row.id,
      target.secret,
      undefined,
    ),
  );
  fireEvent.submit(document.querySelector("#provider-form")!);
  await waitFor(() => expect(save).toHaveBeenCalledOnce());
  expect(common.onOpenChange).not.toHaveBeenCalled();
  expect(endpoint).toHaveValue(nextUrl);
  fireEvent.submit(document.querySelector("#provider-form")!);
  await waitFor(() => expect(common.onOpenChange).toHaveBeenCalledWith(false));
  expect(save.mock.calls[1][0].provider.settingsConfig).toEqual({
    env: { ...env, GOOGLE_GEMINI_BASE_URL: nextUrl },
    config: {},
  });
  expect(authApi.authGetStatus).not.toHaveBeenCalled();
  expect(providersApi.getCurrent).not.toHaveBeenCalled();
});
it("uses remote ZCode keys and restores the redacted key when editing an endpoint", async () => {
  const options = { baseURL: url, apiKey: "[redacted]" };
  renderWithQueryClient(
    <EditProviderDialog
      {...common}
      appId="zcode"
      provider={{
        ...row,
        settingsConfig: {
          kind: "anthropic",
          name: "Fixture",
          options,
          models: {},
        },
      }}
    />,
  );
  const endpoint = await screen.findByDisplayValue(url);
  expect(remoteApi.getProviderState).toHaveBeenCalledWith(
    target.profile,
    "zcode",
    target.secret,
  );
  expect(providersApi.getZCodeLiveProviderIds).not.toHaveBeenCalled();
  fireEvent.change(endpoint, { target: { value: nextUrl } });
  fireEvent.submit(document.querySelector("#provider-form")!);
  await waitFor(() => expect(common.onSubmit).toHaveBeenCalledOnce());
  expect(
    common.onSubmit.mock.calls[0][0].provider.settingsConfig.options,
  ).toEqual({ ...options, baseURL: nextUrl });
  expect(authApi.authGetStatus).not.toHaveBeenCalled();
});
it("reopens Claude Desktop with the refreshed row and keeps a replacement key", async () => {
  const provider = {
    ...row,
    settingsConfig: {
      env: { ANTHROPIC_BASE_URL: url, ANTHROPIC_API_KEY: "[redacted]" },
    },
  };
  const { rerender } = renderWithQueryClient(
    <EditProviderDialog
      {...common}
      appId="claude-desktop"
      provider={provider}
    />,
  );
  const endpoint = await screen.findByDisplayValue(url);
  fireEvent.change(endpoint, { target: { value: nextUrl } });
  fireEvent.change(document.querySelector("#apiKey")!, {
    target: { value: "fixture-replacement" },
  });
  fireEvent.submit(document.querySelector("#provider-form")!);
  await waitFor(() => expect(common.onOpenChange).toHaveBeenCalledWith(false));
  expect(common.onSubmit.mock.calls[0][0].provider.settingsConfig.env).toEqual({
    ANTHROPIC_API_KEY: "fixture-replacement",
    ANTHROPIC_BASE_URL: nextUrl,
  });
  rerender(
    <EditProviderDialog
      {...common}
      open={false}
      appId="claude-desktop"
      provider={provider}
    />,
  );
  const refreshed = {
    ...provider,
    settingsConfig: {
      env: { ...provider.settingsConfig.env, ANTHROPIC_BASE_URL: nextUrl },
    },
  };
  rerender(
    <EditProviderDialog
      {...common}
      appId="claude-desktop"
      provider={refreshed}
    />,
  );
  expect(await screen.findByDisplayValue(nextUrl)).toBeInTheDocument();
  expect(document.querySelector("#apiKey")).toHaveValue("");
  fireEvent.submit(document.querySelector("#provider-form")!);
  await waitFor(() => expect(common.onSubmit).toHaveBeenCalledTimes(2));
  expect(common.onSubmit.mock.calls[1][0].provider.settingsConfig.env).toEqual(
    refreshed.settingsConfig.env,
  );
});
it("does not allow a missing remote agy key to be bypassed with save anyway", async () => {
  renderWithQueryClient(<AddProviderDialog {...common} appId="agy" />);
  fireEvent.click(await screen.findByText("providerPreset.custom"));
  fireEvent.change(document.querySelector('input[name="name"]')!, {
    target: { value: "Test" },
  });
  fireEvent.submit(document.querySelector("#provider-form")!);
  await waitFor(() => expect(document.querySelector("#apiKey")).toHaveFocus());
  expect(
    screen.getByText("providerForm.validation.apiKeyRequired"),
  ).toBeInTheDocument();
  expect(
    screen.queryByText("providerForm.softValidation.saveAnyway"),
  ).toBeNull();
  expect(common.onSubmit).not.toHaveBeenCalled();
  expect(authApi.authGetStatus).not.toHaveBeenCalled();
});

it.each(["agy", "zcode", "claude-desktop"] as const)(
  "creates a custom %s provider without native actions",
  async (appId) => {
    renderWithQueryClient(<AddProviderDialog {...common} appId={appId} />);
    fireEvent.click(await screen.findByText("providerPreset.custom"));
    const set = (selector: string, value: string) =>
      fireEvent.change(document.querySelector(selector)!, {
        target: { value },
      });
    set('input[name="name"]', "Fixture");
    if (appId === "zcode") set("#zcode-key", "fixture");
    set(appId === "zcode" ? "#zcode-baseurl" : "#baseUrl", url);
    set("#apiKey", "fixture-key");
    fireEvent.submit(document.querySelector("#provider-form")!);
    await waitFor(() => expect(common.onSubmit).toHaveBeenCalledOnce());
    const data = common.onSubmit.mock.calls[0][0];
    expect(JSON.stringify(data.settingsConfig)).toContain("fixture-key");
    if (appId === "zcode") expect(data.providerKey).toBe("fixture");
    expect(data.ensureClaudeDesktopOfficialSeed).toBeUndefined();
    expect(authApi.authGetStatus).not.toHaveBeenCalled();
    expect(providersApi.getZCodeLiveProviderIds).not.toHaveBeenCalled();
  },
);
