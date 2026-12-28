import { qoderEdition } from "@/config/qoder";
import { workbuddyEdition } from "@/config/workbuddy";
import {
  invalidateAgyLoginCaches,
  invalidateClaudeOfficialLoginCaches,
  invalidateGrokCliLoginCaches,
} from "@/lib/query/subscription";
import { invalidateZcodeProviderCaches } from "@/hooks/useZcode";
import { appHas } from "@/config/appSpecs";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import { copyText } from "@/lib/clipboard";
import {
  providersApi,
  sessionsApi,
  settingsApi,
  type AppId,
  type ManagementTarget,
} from "@/lib/api";
import { showDesktopRestartableToast } from "@/utils/desktopRestartToast";
import type { DeleteSessionOptions } from "@/lib/api/sessions";
import type {
  ProviderEditorSave,
  ProviderMutationResult,
  SwitchResult,
} from "@/lib/api/providers";
import { parseLiveEditConflict } from "@/lib/errors/liveEditConflict";
import type { Provider, SessionMeta, Settings } from "@/types";
import {
  extractErrorMessage,
  translateKimiProviderMutationError,
  translatePiProviderMutationError,
} from "@/utils/errorUtils";
import { generateUUID } from "@/utils/uuid";
import { openclawKeys } from "@/hooks/useOpenClaw";
import { invalidateHermesProviderCaches } from "@/hooks/useHermes";
import { proxyKeys } from "@/lib/query/proxy";
import { usageKeys } from "@/lib/query/usage";
import {
  omoKeys,
  omoSlimKeys,
  openCodeRuntimeModelsQueryKey,
} from "@/lib/query/omo";
import { sessionKeys } from "@/lib/query/sessions";
import { invalidatePiProviderCaches } from "@/lib/query/pi";
import { isPiFamilyApp } from "@/config/appConfig";
import { GROKBUILD_OFFICIAL_PROVIDER_ID } from "@/utils/providerCapabilities";

const targetKey = (target: ManagementTarget) =>
  target.type === "remote" ? `remote:${target.profile.id}` : "local";

const providerQueryKey = (appId: AppId, target: ManagementTarget) => [
  "providers",
  appId,
  targetKey(target),
];

const invalidateOpenCodeDerivedState = async (
  queryClient: ReturnType<typeof useQueryClient>,
  target: ManagementTarget,
) => {
  const key = targetKey(target);
  await queryClient.invalidateQueries({
    queryKey: ["opencodeLiveProviderIds", key],
  });
  await queryClient.invalidateQueries({
    queryKey: openCodeRuntimeModelsQueryKey(target),
  });
  await queryClient.invalidateQueries({
    queryKey: omoKeys.currentProviderId(key),
  });
  await queryClient.invalidateQueries({
    queryKey: omoSlimKeys.currentProviderId(key),
  });
};

function extractClientConfigChanged(
  result: ProviderMutationResult | boolean | undefined,
): boolean {
  return Boolean(
    result && typeof result === "object" && result.clientConfigChanged,
  );
}

export const useAddProviderMutation = (
  appId: AppId,
  target: ManagementTarget = { type: "local" },
) => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: async (
      providerInput: Omit<Provider, "id"> & {
        providerKey?: string;
        addToLive?: boolean;
        ensureClaudeDesktopOfficialSeed?: boolean;
        ensureGrokBuildOfficialSeed?: boolean;
        editorSave?: ProviderEditorSave;
      },
    ) => {
      const {
        providerKey: _providerKey,
        addToLive,
        ensureClaudeDesktopOfficialSeed,
        ensureGrokBuildOfficialSeed,
        editorSave,
        ...rest
      } = providerInput;

      if (appId === "claude-desktop" && ensureClaudeDesktopOfficialSeed) {
        const inserted =
          await providersApi.ensureClaudeDesktopOfficialProvider(target);
        const providers = await providersApi.getAll(appId, target);
        const officialProvider = providers["claude-desktop-official"];
        if (!officialProvider) {
          throw new Error("Claude Desktop official provider was not created");
        }
        return {
          provider: officialProvider,
          alreadyExisted: !inserted,
          clientConfigChanged: false,
        };
      }

      if (appId === "grokbuild" && ensureGrokBuildOfficialSeed) {
        const inserted =
          await providersApi.ensureGrokBuildOfficialProvider(target);
        const providers = await providersApi.getAll(appId, target);
        const officialProvider = providers[GROKBUILD_OFFICIAL_PROVIDER_ID];
        if (!officialProvider) {
          throw new Error("Grok Build official provider was not created");
        }
        return {
          provider: officialProvider,
          alreadyExisted: !inserted,
          clientConfigChanged: false,
        };
      }

      let id: string;
      let liveTarget = addToLive;

      if (appId === "copilot") {
        // Copilot CLI：自带模型卡的 id 就是 providers.json 里的供应商名（表单填的）；官方卡
        // 没有 provider 节点，用随机 id，也从不写进 providers.json
        id = providerInput.providerKey || generateUUID();
        if (!providerInput.providerKey) liveTarget = false;
      } else if (appHas(appId, "additive")) {
        if (
          providerInput.category === "omo" ||
          providerInput.category === "omo-slim"
        ) {
          const prefix = providerInput.category === "omo" ? "omo" : "omo-slim";
          id = `${prefix}-${generateUUID()}`;
        } else {
          if (!providerInput.providerKey) {
            throw new Error(`Provider key is required for ${appId}`);
          }
          id = providerInput.providerKey;
        }
      } else {
        id = generateUUID();
      }

      const newProvider: Provider = {
        ...rest,
        id,
        createdAt: Date.now(),
      };
      delete (newProvider as any).providerKey;

      // 第 4 参是 target、第 5 参是 editorSave：两者都是必传的位置参数，
      // 顺序写错会让远端保存带上本机目标或丢掉冲突保护。
      const mutation = await providersApi.add(
        newProvider,
        appId,
        liveTarget,
        target,
        editorSave,
      );
      return {
        provider: newProvider,
        alreadyExisted: false,
        clientConfigChanged: extractClientConfigChanged(mutation),
      };
    },
    onSuccess: async (result) => {
      await queryClient.invalidateQueries({
        queryKey: providerQueryKey(appId, target),
      });

      if (appId === "opencode") {
        await invalidateOpenCodeDerivedState(queryClient, target);
      }

      if (appId === "openclaw") {
        await queryClient.invalidateQueries({
          queryKey: [...openclawKeys.health, targetKey(target)],
        });
      }

      if (appId === "hermes") {
        await invalidateHermesProviderCaches(queryClient, target);
      } else if (appId === "zcode" && target.type === "local") {
        await invalidateZcodeProviderCaches(queryClient);
      }

      if (target.type === "local") {
        try {
          await providersApi.updateTrayMenu();
        } catch (trayError) {
          console.error(
            "Failed to update tray menu after adding provider",
            trayError,
          );
        }
      }

      if (result.alreadyExisted) {
        toast.info(
          t("notifications.officialProviderExists", {
            defaultValue: "该官方供应商已存在，无需重复添加",
          }),
          {
            closeButton: true,
          },
        );
      } else {
        const addedMessage = t("notifications.providerAdded", {
          defaultValue: "供应商已添加",
        });
        if (
          target.type === "local" &&
          result.clientConfigChanged &&
          appHas(appId, "desktopApp") &&
          appHas(appId, "restartToApply")
        ) {
          showDesktopRestartableToast({
            app: appId,
            message: addedMessage,
            t,
            options: { closeButton: true },
            queryClient,
            requireRunning: false,
            appendRestartHint: true,
          });
        } else {
          toast.success(addedMessage, {
            closeButton: true,
          });
        }
      }
    },
    onError: (error: Error) => {
      // 编辑冲突由对话框让用户选保留哪一边，不弹失败提示。
      if (parseLiveEditConflict(error)) return;
      const rawDetail = extractErrorMessage(error);
      const detail =
        (isPiFamilyApp(appId)
          ? translatePiProviderMutationError(rawDetail, t)
          : appId === "kimi"
            ? translateKimiProviderMutationError(rawDetail, t)
            : "") ||
        rawDetail ||
        t("common.unknown");
      toast.error(
        t("notifications.addFailed", {
          defaultValue: "添加供应商失败: {{error}}",
          error: detail,
        }),
      );
    },
    onSettled: async (_data, _error, variables) => {
      if (
        appId === "grokbuild" &&
        target.type === "local" &&
        (variables.category === "official" ||
          variables.ensureGrokBuildOfficialSeed)
      ) {
        await invalidateGrokCliLoginCaches(queryClient);
      } else if (isPiFamilyApp(appId)) {
        await invalidatePiProviderCaches(queryClient, appId, target);
      }
    },
  });
};

export const useUpdateProviderMutation = (
  appId: AppId,
  target: ManagementTarget = { type: "local" },
) => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: async ({
      provider,
      originalId,
      editorSave,
    }: {
      provider: Provider;
      originalId?: string;
      editorSave?: ProviderEditorSave;
    }) => {
      const mutation = await providersApi.update(
        provider,
        appId,
        originalId,
        target,
        editorSave,
      );
      return {
        provider,
        clientConfigChanged: extractClientConfigChanged(mutation),
      };
    },
    onSuccess: async (result, variables) => {
      const { provider, clientConfigChanged } = result;
      await queryClient.invalidateQueries({
        queryKey: providerQueryKey(appId, target),
      });
      await queryClient.invalidateQueries({
        queryKey: usageKeys.script(provider.id, appId, target),
      });
      if (variables.originalId && variables.originalId !== provider.id) {
        await queryClient.invalidateQueries({
          queryKey: usageKeys.script(variables.originalId, appId, target),
        });
      }
      if (appId === "openclaw") {
        await queryClient.invalidateQueries({
          queryKey: [...openclawKeys.health, targetKey(target)],
        });
      }
      if (appId === "hermes") {
        await invalidateHermesProviderCaches(queryClient, target);
      } else if (appId === "zcode" && target.type === "local") {
        await invalidateZcodeProviderCaches(queryClient);
      }
      const updateMessage = t("notifications.updateSuccess", {
        defaultValue: "供应商更新成功",
      });
      if (
        target.type === "local" &&
        clientConfigChanged &&
        appHas(appId, "desktopApp") &&
        appHas(appId, "restartToApply")
      ) {
        showDesktopRestartableToast({
          app: appId,
          message: updateMessage,
          t,
          options: { closeButton: true },
          queryClient,
          requireRunning: false,
          appendRestartHint: true,
        });
      } else {
        toast.success(updateMessage, {
          closeButton: true,
        });
      }
    },
    onError: (error: Error) => {
      // 编辑冲突由对话框让用户选保留哪一边，不弹失败提示。
      if (parseLiveEditConflict(error)) return;
      const rawDetail = extractErrorMessage(error);
      const detail =
        (isPiFamilyApp(appId)
          ? translatePiProviderMutationError(rawDetail, t)
          : appId === "kimi"
            ? translateKimiProviderMutationError(rawDetail, t)
            : "") ||
        rawDetail ||
        t("common.unknown");
      toast.error(
        t("notifications.updateFailed", {
          defaultValue: "更新供应商失败: {{error}}",
          error: detail,
        }),
      );
    },
    onSettled: async () => {
      if (appId === "grokbuild" && target.type === "local") {
        await invalidateGrokCliLoginCaches(queryClient);
      } else if (isPiFamilyApp(appId)) {
        await invalidatePiProviderCaches(queryClient, appId, target);
      } else if (appId === "agy" && target.type === "local") {
        await invalidateAgyLoginCaches(queryClient, { awaitQuota: false });
      } else if (appId === "kimi" || appId === "qoder") {
        // 默认模型可能在 Kimi Code / Qoder 里改过：失败时也重读，页面上的「默认」才跟得上
        await queryClient.invalidateQueries({
          queryKey: providerQueryKey("kimi", target),
        });
      }
    },
  });
};

export const useDeleteProviderMutation = (
  appId: AppId,
  target: ManagementTarget = { type: "local" },
) => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: async (providerId: string) => {
      const mutation = await providersApi.delete(providerId, appId, target);
      return extractClientConfigChanged(mutation);
    },
    onSuccess: async (clientConfigChanged) => {
      await queryClient.invalidateQueries({
        queryKey: providerQueryKey(appId, target),
      });

      if (appId === "opencode") {
        await invalidateOpenCodeDerivedState(queryClient, target);
      }

      if (appId === "openclaw") {
        await queryClient.invalidateQueries({
          queryKey: [...openclawKeys.health, targetKey(target)],
        });
      }

      if (appId === "hermes") {
        await invalidateHermesProviderCaches(queryClient, target);
      } else if (appId === "zcode" && target.type === "local") {
        await invalidateZcodeProviderCaches(queryClient);
      }

      if (target.type === "local") {
        try {
          await providersApi.updateTrayMenu();
        } catch (trayError) {
          console.error(
            "Failed to update tray menu after deleting provider",
            trayError,
          );
        }
      }

      const deleteMessage = t("notifications.deleteSuccess", {
        defaultValue: "供应商已删除",
      });
      if (
        target.type === "local" &&
        clientConfigChanged &&
        appHas(appId, "desktopApp") &&
        appHas(appId, "restartToApply")
      ) {
        showDesktopRestartableToast({
          app: appId,
          message: deleteMessage,
          t,
          options: { closeButton: true },
          queryClient,
          requireRunning: false,
          appendRestartHint: true,
        });
      } else {
        toast.success(deleteMessage, {
          closeButton: true,
        });
      }
    },
    onError: (error: Error) => {
      const rawDetail = extractErrorMessage(error);
      const detail =
        (isPiFamilyApp(appId)
          ? translatePiProviderMutationError(rawDetail, t)
          : appId === "kimi"
            ? translateKimiProviderMutationError(rawDetail, t)
            : "") ||
        rawDetail ||
        t("common.unknown");
      toast.error(
        t("notifications.deleteFailed", {
          defaultValue: "删除供应商失败: {{error}}",
          error: detail,
        }),
      );
    },
    onSettled: async () => {
      if (isPiFamilyApp(appId)) {
        await invalidatePiProviderCaches(queryClient, appId, target);
      } else if (appId === "kimi") {
        // 默认模型可能在 Kimi Code 里改过：失败时也重读，页面上的「默认」才跟得上
        await queryClient.invalidateQueries({
          queryKey: providerQueryKey("kimi", target),
        });
      }
    },
  });
};

export const useSwitchProviderMutation = (
  appId: AppId,
  target: ManagementTarget = { type: "local" },
) => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: async (providerId: string): Promise<SwitchResult> => {
      return await providersApi.switch(providerId, appId, target);
    },
    onSuccess: async () => {
      await queryClient.invalidateQueries({
        queryKey: providerQueryKey(appId, target),
      });
      if (appId === "claude" && target.type === "local") {
        // 切到绑了账号的官方卡时，后端可能把原来的默认登录收成了新账号：授权中心要重读
        await invalidateClaudeOfficialLoginCaches(queryClient);
      }
      if (appId === "claude-desktop") {
        await queryClient.invalidateQueries({
          queryKey: proxyKeys.status(target),
        });
        if (target.type === "local") {
          await queryClient.invalidateQueries({
            queryKey: ["claudeDesktopStatus"],
          });
        }
      }

      // OpenCode/OpenClaw: also invalidate live provider IDs cache to update button state
      if (appId === "opencode") {
        await invalidateOpenCodeDerivedState(queryClient, target);
      }
      if (appId === "openclaw") {
        await queryClient.invalidateQueries({
          queryKey: openclawKeys.liveProviderIds(targetKey(target)),
        });
        await queryClient.invalidateQueries({
          queryKey: [...openclawKeys.defaultModel, targetKey(target)],
        });
        await queryClient.invalidateQueries({
          queryKey: [...openclawKeys.health, targetKey(target)],
        });
      }
      if (appId === "hermes") {
        await invalidateHermesProviderCaches(queryClient, target);
      } else if (appId === "zcode" && target.type === "local") {
        await invalidateZcodeProviderCaches(queryClient);
      }

      if (target.type === "local") {
        try {
          await providersApi.updateTrayMenu();
        } catch (trayError) {
          console.error(
            "Failed to update tray menu after switching provider",
            trayError,
          );
        }
      }
    },
    onError: (error: Error) => {
      const detail = extractErrorMessage(error) || t("common.unknown");

      toast.error(
        t("notifications.switchFailedTitle", { defaultValue: "切换失败" }),
        {
          description: t("notifications.switchFailed", {
            defaultValue: "切换失败：{{error}}",
            error: detail,
          }),
          duration: 6000,
          action: {
            label: t("common.copy", { defaultValue: "复制" }),
            onClick: () => {
              void copyText(detail).catch(() => undefined);
            },
          },
        },
      );
    },
    onSettled: async () => {
      if (appId === "agy" && target.type === "local")
        await invalidateAgyLoginCaches(queryClient, { awaitQuota: false });
      if (appId === "grokbuild" && target.type === "local") {
        await invalidateGrokCliLoginCaches(queryClient);
      } else if (isPiFamilyApp(appId)) {
        await invalidatePiProviderCaches(queryClient, appId, target);
      }
    },
  });
};

export const useDeleteSessionMutation = (
  target: ManagementTarget = { type: "local" },
) => {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: async (input: DeleteSessionOptions) => {
      await sessionsApi.delete(input, target);
      return input;
    },
    onSuccess: async (input) => {
      const sessionsKey = ["sessions", targetKey(target)];
      const deleted = queryClient
        .getQueryData<SessionMeta[]>(sessionsKey)
        ?.find(
          (session) =>
            session.providerId === input.providerId &&
            session.sessionId === input.sessionId &&
            session.sourcePath === input.sourcePath,
        );
      const deletedTitle = deleted?.title?.trim() || deleted?.summary?.trim();
      queryClient.setQueryData<SessionMeta[]>(sessionsKey, (current) =>
        (current ?? []).filter(
          (session) =>
            !(
              session.providerId === input.providerId &&
              session.sessionId === input.sessionId &&
              session.sourcePath === input.sourcePath
            ),
        ),
      );
      // 会话读取链的键在 sessions 批次统一（参见实施记录 B3：helper 载荷契约）。
      // 这里两种形态都清：本仓库按 target 分槽的行内键，以及上游 sessionKeys；
      // 删一个不存在的键是空操作，两边都能避免删完还留着缓存。
      queryClient.removeQueries({
        queryKey: [
          "sessionMessages",
          targetKey(target),
          input.providerId,
          input.sourcePath,
        ],
      });
      queryClient.removeQueries({
        queryKey: sessionKeys.messages(input.providerId, input.sourcePath),
      });
      queryClient.removeQueries({
        queryKey: sessionKeys.transcript(input.providerId, input.sourcePath),
      });

      await queryClient.invalidateQueries({ queryKey: sessionsKey });

      toast.success(
        deletedTitle
          ? t("sessionManager.sessionDeletedNamed", { title: deletedTitle })
          : t("sessionManager.sessionDeleted", {
              defaultValue: "会话已删除",
            }),
      );
    },
    onError: (error: Error) => {
      const detail = extractErrorMessage(error) || t("common.unknown");
      toast.error(
        t("sessionManager.deleteFailed", {
          defaultValue: "删除会话失败: {{error}}",
          error: detail,
        }),
      );
    },
  });
};

export const useSaveSettingsMutation = () => {
  const queryClient = useQueryClient();
  const { i18n } = useTranslation();

  return useMutation({
    mutationFn: async (settings: Settings) => {
      // 保存前的版本要在保存前从缓存里取：没选版本时改界面语言也会换版本
      const previous = queryClient.getQueryData<Settings>(["settings"]);
      await settingsApi.save(settings);
      return {
        qoderEditionChanged:
          qoderEdition(previous, i18n.language) !==
          qoderEdition(settings, i18n.language),
        workbuddyEditionChanged:
          workbuddyEdition(previous, i18n.language) !==
          workbuddyEdition(settings, i18n.language),
      };
    },
    onSuccess: async ({ qoderEditionChanged, workbuddyEditionChanged }) => {
      await queryClient.invalidateQueries({
        queryKey: ["settings"],
        exact: true,
      });
      await queryClient.invalidateQueries({
        queryKey: openCodeRuntimeModelsQueryKey({ type: "local" }),
      });
      // 供应商列表的键不带版本：换了版本不重读，就还显示上一个版本的「已添加 / 默认」
      if (qoderEditionChanged) {
        await queryClient.invalidateQueries({
          queryKey: ["providers", "qoder", "local"],
        });
      }
      if (workbuddyEditionChanged) {
        await queryClient.invalidateQueries({
          queryKey: ["providers", "workbuddy", "local"],
        });
      }
    },
  });
};
