import { QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";
import { KimiProviderForm } from "@/components/providers/forms/KimiProviderForm";
import { CopilotProviderForm } from "@/components/providers/forms/CopilotProviderForm";
import { WorkBuddyProviderForm } from "@/components/providers/forms/WorkBuddyProviderForm";
import { CodebuddyProviderForm } from "@/components/providers/forms/CodebuddyProviderForm";
import { QoderProviderForm } from "@/components/providers/forms/QoderProviderForm";
import { McodeProviderForm } from "@/components/providers/forms/McodeProviderForm";
import type { ProviderFormProps } from "@/components/providers/forms/ProviderForm";
import { remoteApi, type ManagementTarget } from "@/lib/api/remote";
import { authApi, providersApi, settingsApi } from "@/lib/api";
import {
  hideRemoteProviderConfigSecretsForDisplay,
  restoreRemoteProviderConfigSecretsForSubmit,
} from "@/utils/providerConfigUtils";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/components/JsonEditor", () => ({
  default: ({ value }: { value: string }) => (
    <textarea readOnly value={value} />
  ),
}));
const target = {
  type: "remote",
  profile: {
    id: "fixture",
    name: "test",
    host: "example.invalid",
    port: 22,
    username: "tester",
    authMethod: { type: "password" },
    helperPath: "helper",
    createdAt: 0,
    updatedAt: 0,
  },
  secret: { password: "fixture-password" },
} satisfies ManagementTarget;
const baseUrl = "https://example.invalid/v1";
const apiKey = "[redacted]";
const cases = [
  {
    appId: "kimi",
    Form: KimiProviderForm,
    config: {
      provider: { type: "openai", base_url: baseUrl, api_key: apiKey },
      models: { sample: { model: "sample", max_context_size: 8192 } },
    },
    keyPath: "provider.api_key",
  },
  {
    appId: "copilot",
    Form: CopilotProviderForm,
    config: {
      provider: { type: "openai", baseUrl, apiKey },
      models: [{ id: "sample" }],
    },
    keyPath: "provider.apiKey",
  },
  {
    appId: "qoder",
    Form: QoderProviderForm,
    config: { baseUrl, apiKey, models: [{ model: "sample" }] },
    keyPath: "apiKey",
  },
  {
    appId: "workbuddy",
    Form: WorkBuddyProviderForm,
    config: { url: baseUrl, apiKey, models: [{ id: "sample" }] },
    keyPath: "apiKey",
  },
  {
    appId: "codebuddy",
    Form: CodebuddyProviderForm,
    config: { url: baseUrl, apiKey },
    keyPath: "apiKey",
  },
  {
    appId: "dsh",
    Form: McodeProviderForm,
    config: {
      options: { baseURL: baseUrl, apiKey },
      models: { sample: { name: "Sample" } },
    },
    keyPath: "options.apiKey",
  },
] as const;

beforeEach(() => {
  vi.spyOn(remoteApi, "getProviderState").mockResolvedValue({
    providers: {},
    currentProviderId: "",
  });
  vi.spyOn(remoteApi, "getSettings").mockResolvedValue({
    showInTray: false,
    minimizeToTrayOnClose: false,
  });
  vi.spyOn(providersApi, "getAll");
  vi.spyOn(providersApi, "getWorkBuddyModelOwners");
  vi.spyOn(settingsApi, "getConfigDir");
  vi.spyOn(authApi, "authGetStatus");
});
afterEach(() => {
  vi.restoreAllMocks();
});

describe.each(cases)(
  "remote $appId custom provider",
  ({ appId, Form, config, keyPath }) => {
    function setup(initialData?: ProviderFormProps["initialData"]) {
      const client = createTestQueryClient();
      const onSubmit = vi.fn<ProviderFormProps["onSubmit"]>();
      render(
        <QueryClientProvider client={client}>
          <Form
            appId={appId}
            target={target}
            providerId={initialData ? "fixture-card" : undefined}
            initialData={initialData}
            onSubmit={onSubmit}
            onCancel={vi.fn()}
            submitLabel="Save"
          />
        </QueryClientProvider>,
      );
      return { client, onSubmit };
    }
    it("creates a custom card without local accounts, paths or discovery", async () => {
      const { client, onSubmit } = setup();
      await waitFor(() =>
        expect(
          client.getQueryData(["providers", appId, "remote:fixture"]),
        ).toBeDefined(),
      );
      expect(remoteApi.getProviderState).toHaveBeenCalledWith(
        target.profile,
        appId,
        target.secret,
      );
      if (appId === "qoder" || appId === "workbuddy")
        expect(remoteApi.getSettings).toHaveBeenCalledWith(
          target.profile,
          target.secret,
        );
      expect(providersApi.getAll).not.toHaveBeenCalled();
      expect(settingsApi.getConfigDir).not.toHaveBeenCalled();
      expect(authApi.authGetStatus).not.toHaveBeenCalled();
      expect(providersApi.getWorkBuddyModelOwners).not.toHaveBeenCalled();
      expect(document.querySelector('input[type="password"]')).toBeEnabled();
      expect(screen.queryByText("providerForm.fetchModels")).toBeNull();
      const set = (element: Element, value: string) =>
        fireEvent.change(element, { target: { value } });
      set(screen.getByPlaceholderText("provider.namePlaceholder"), "Created");
      set(document.querySelector('input[type="password"]')!, "fixture-key");
      const idField = {
        copilot: "copilot-provider-id",
        codebuddy: "codebuddy-model-id",
        dsh: "mcode-provider-key",
        kimi: "kimi-provider-key",
        workbuddy: "workbuddy-provider-key",
        qoder: "qoder-provider-key",
      };
      const urlField = {
        copilot: "copilot-base-url",
        codebuddy: "codebuddy-url",
        dsh: "opencode-baseurl",
        kimi: "kimi-base-url",
        workbuddy: "workbuddy-url",
        qoder: "qoder-base-url",
      };
      set(document.getElementById(idField[appId])!, "fixture-id");
      set(document.getElementById(urlField[appId])!, baseUrl);
      if (appId !== "codebuddy") {
        fireEvent.click(
          screen.getByText(
            appId === "dsh" ? "Add manually" : "opencode.addModel",
          ),
        );
        const model =
          appId === "dsh"
            ? screen.getByPlaceholderText("Model ID")
            : screen.getByLabelText("opencode.modelId");
        set(model, "fixture-model");
        fireEvent.blur(model);
      }
      fireEvent.click(screen.getByRole("button", { name: "Save" }));
      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
      const [saved] = onSubmit.mock.calls[0];
      expect(saved).toMatchObject({
        providerKey: "fixture-id",
        presetCategory: "custom",
      });
      expect(JSON.parse(saved.settingsConfig)).toHaveProperty(
        keyPath,
        "fixture-key",
      );
    });
    it("preserves a masked key on retry and accepts a replacement", async () => {
      const { onSubmit } = setup({
        name: "Example",
        category: "custom",
        settingsConfig: hideRemoteProviderConfigSecretsForDisplay(
          appId,
          config,
        ),
        secretReferenceConfig: config,
      });
      const key = screen.getByPlaceholderText(
        "apiKeyInput.keepCurrentPlaceholder",
      );
      expect(key).toHaveValue("");
      const save = screen.getByRole("button", { name: "Save" });
      fireEvent.change(
        screen.getByPlaceholderText("provider.namePlaceholder"),
        { target: { value: "Updated" } },
      );
      onSubmit.mockRejectedValueOnce(new Error("fixture failure"));
      fireEvent.click(save);
      expect(await screen.findByRole("alert")).toHaveTextContent(
        "fixture failure",
      );
      expect(save).toBeEnabled();
      fireEvent.click(save);
      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(2));
      const [saved] = onSubmit.mock.calls[1];
      expect(saved).toMatchObject({
        name: "Updated",
        providerKey: "fixture-card",
      });
      expect(
        restoreRemoteProviderConfigSecretsForSubmit(
          appId,
          config,
          JSON.parse(saved.settingsConfig),
        ),
      ).toHaveProperty(keyPath, apiKey);
      fireEvent.change(key, { target: { value: "fixture-replacement" } });
      fireEvent.click(save);
      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(3));
      expect(
        JSON.parse(onSubmit.mock.calls[2][0].settingsConfig),
      ).toHaveProperty(keyPath, "fixture-replacement");
    });
    it("rejects an official card before mounting account controls", () => {
      setup({ name: "Official", category: "official", settingsConfig: config });
      expect(screen.getByRole("status")).toHaveTextContent("remote.localOnly");
      expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
      expect(authApi.authGetStatus).not.toHaveBeenCalled();
    });
  },
);

it.each([{ api_key_env: apiKey }, { env: { OPENAI_API_KEY: apiKey } }])(
  "keeps a remote Kimi environment credential on edit (%o)",
  async (credential) => {
    const config = {
      provider: { type: "openai", base_url: baseUrl, ...credential },
      models: { sample: { model: "sample", max_context_size: 8192 } },
    };
    const onSubmit = vi.fn<ProviderFormProps["onSubmit"]>();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <KimiProviderForm
          appId="kimi"
          target={target}
          providerId="example"
          initialData={{
            name: "Example",
            settingsConfig: hideRemoteProviderConfigSecretsForDisplay(
              "kimi",
              config,
            ),
            secretReferenceConfig: config,
          }}
          onSubmit={onSubmit}
          onCancel={vi.fn()}
          submitLabel="Save"
        />
      </QueryClientProvider>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    const saved = JSON.parse(onSubmit.mock.calls[0][0].settingsConfig);
    expect(
      restoreRemoteProviderConfigSecretsForSubmit("kimi", config, saved)
        .provider,
    ).toMatchObject(credential);
  },
);
