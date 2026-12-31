import { useRemotePollingAllowed } from "@/hooks/useRemotePolling";
import { useEffect } from "react";
import { useQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import { proxyApi } from "@/lib/api/proxy";
import { toast } from "@/lib/toast";
import { subscribeWindowFocus } from "@/lib/windowActivity";
import { useTranslation } from "react-i18next";
import type {
  AppModeView,
  GlobalProxyConfig,
  AppProxyConfig,
  ProxyStack,
  ProxyStackWriteError,
  ProxyTakeoverStatus,
  StackRoleBindings,
} from "@/types/proxy";
import type { ManagementTarget } from "@/lib/api/remote";
import {
  getManagementTargetKey,
  LOCAL_MANAGEMENT_TARGET,
} from "@/lib/managementTarget";
import { extractErrorMessage } from "@/utils/errorUtils";
import { getAppLabel } from "@/config/appConfig";
import { appHas } from "@/config/appSpecs";
import type { AppId } from "@/lib/api";
import { showDesktopRestartableToast } from "@/utils/desktopRestartToast";

export const proxyKeys = {
  status: (target: ManagementTarget = LOCAL_MANAGEMENT_TARGET) =>
    ["proxyStatus", getManagementTargetKey(target)] as const,
  takeoverStatus: (target: ManagementTarget = LOCAL_MANAGEMENT_TARGET) =>
    ["proxyTakeoverStatus", getManagementTargetKey(target)] as const,
  globalConfig: (target: ManagementTarget = LOCAL_MANAGEMENT_TARGET) =>
    ["globalProxyConfig", getManagementTargetKey(target)] as const,
  appConfig: (
    appType: string,
    target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
  ) => ["appProxyConfig", getManagementTargetKey(target), appType] as const,
  clientHost: ["proxyClientHost"] as const,
};

// ========== 代理服务器状态 Hooks ==========

/**
 * 获取代理服务器状态
 */
export function useProxyStatusQuery(
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
) {
  const polling = useRemotePollingAllowed(target);
  return useQuery({
    queryKey: proxyKeys.status(target),
    queryFn: () => proxyApi.getProxyStatus(target),
    // 仅在服务运行时轮询
    refetchInterval: (query) =>
      polling && query.state.data?.running ? 2000 : false,
    // 保持之前的数据，避免闪烁
    placeholderData: (previousData) => previousData,
  });
}

/**
 * 获取各应用接管状态
 */
export function useProxyTakeoverStatus(
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
  poll = true,
) {
  const polling = useRemotePollingAllowed(target);
  return useQuery({
    queryKey: proxyKeys.takeoverStatus(target),
    queryFn: () => proxyApi.getProxyTakeoverStatus(target),
    enabled: true,
    refetchInterval: poll && polling ? 2000 : false,
    ...(poll
      ? {}
      : {
          placeholderData: (previousData: ProxyTakeoverStatus | undefined) =>
            previousData,
        }),
  });
}

/**
 * 应用的模式状态（直连 / 路由 / 聚合、路由目标、直连那家）。放在 ["providers", appId] 前缀下：
 * 进出模式、切换供应商时随供应商列表一起失效。
 */
export function useAppMode(
  appType: string,
  enabled = true,
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
) {
  return useQuery({
    queryKey: [
      "providers",
      appType,
      getManagementTargetKey(target),
      "mode",
    ] as const,
    queryFn: () => proxyApi.getAppMode(appType, target),
    enabled,
    staleTime: 30_000,
    placeholderData: (previous: AppModeView | undefined) => previous,
  });
}

/**
 * 直连供应商（路由模式下退出路由时写回的那家）。
 * 放在 ["providers", appId] 前缀下：切换、编辑供应商时随供应商列表一起失效。
 */
export function useDirectProviderId(
  appType: string,
  enabled: boolean,
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
) {
  return useQuery({
    queryKey: [
      "providers",
      appType,
      getManagementTargetKey(target),
      "direct",
    ] as const,
    queryFn: () => proxyApi.getDirectProvider(appType, target),
    enabled,
  });
}

/**
 * Stack 模型名单。放在 ["providers", appId] 前缀下：编辑、删除供应商时随列表一起失效。
 */
export function useProxyStack(
  appType: string,
  enabled: boolean,
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
) {
  const query = useQuery({
    queryKey: [
      "providers",
      appType,
      getManagementTargetKey(target),
      "stack",
    ] as const,
    queryFn: () => proxyApi.getProxyStack(appType, target),
    enabled,
  });
  const { refetch } = query;
  // Codex 的「仍在用旧配置」随这份结果返回，用户在别的窗口重启 Codex 后要重查才会消失。
  // refetchOnWindowFocus 只在窗口由隐藏变可见时触发（见 windowActivity），切回一直可见的窗口得自己监听。
  useEffect(() => {
    if (!enabled || appType !== "codex") return;
    return subscribeWindowFocus(() => {
      void refetch({ cancelRefetch: false });
    });
  }, [appType, enabled, refetch]);
  return query;
}

function isStackWriteError(error: unknown): error is ProxyStackWriteError {
  return (
    typeof error === "object" &&
    error !== null &&
    typeof (error as ProxyStackWriteError).partial === "boolean"
  );
}

/**
 * 把一家加入或移出 Stack 模型。Claude Code 运行中就会读到改过的 settings.json；Codex、
 * Claude Desktop、Antigravity 只在启动时读配置或模型目录，成功后提示重启。失败分两种：
 * 什么都没改（弹后端的错误），已部分写入（下次操作或重启 CC Switch 时补完）。两种都按
 * 后端的状态重新显示，不在前端假设名单不变。
 */
export function useSetProxyStackMember(
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
) {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: ({
      appType,
      providerId,
      enabled,
    }: {
      appType: string;
      providerId: string;
      enabled: boolean;
    }) => proxyApi.setProxyStackMember(appType, providerId, enabled, target),
    onSuccess: (notice, variables) => {
      const stackMessage = t(
        // 这两个客户端只在启动时读配置（Desktop 的模型列表写在配置里）
        variables.appType === "codex" || variables.appType === "claude-desktop"
          ? "provider.stackSaved"
          : "provider.stackSavedLive",
        { client: getAppLabel(variables.appType) },
      );
      const stackOptions = {
        description: variables.enabled
          ? t("provider.stackReselectHint")
          : undefined,
        closeButton: true,
      };
      if (
        appHas(variables.appType, "desktopApp") &&
        appHas(variables.appType, "restartToApply")
      ) {
        showDesktopRestartableToast({
          app: variables.appType as AppId,
          message: stackMessage,
          t,
          options: stackOptions,
          queryClient,
          requireRunning: false,
          appendRestartHint:
            variables.appType !== "codex" &&
            variables.appType !== "claude-desktop",
        });
      } else {
        toast.success(stackMessage, stackOptions);
      }
      if (notice) {
        toast.warning(t(`provider.${notice}`), { closeButton: true });
      }
    },
    onError: (error: unknown) => {
      if (isStackWriteError(error) && error.partial) {
        toast.warning(t("provider.stackPartial"), {
          description: error.message,
          closeButton: true,
        });
        return;
      }
      toast.error(
        t("provider.stackFailed", { error: extractErrorMessage(error) }),
      );
    },
    onSettled: (_data, _error, variables) => {
      queryClient.invalidateQueries({
        queryKey: ["providers", variables.appType],
      });
    },
  });
}

/**
 * 保存 Claude Code 聚合的四档模型绑定（一次提交；缺的档跟随当前默认供应商）。
 * Claude Code 运行中就会读到改过的 settings.json，立即生效。失败和增删 Stack 模型一样
 * 分两种：什么都没改（弹后端的错误），已部分写入（下次操作或重启 CC Switch 时补完）。
 */
export function useSetProxyStackRoleBindings() {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: ({
      appType,
      bindings,
    }: {
      appType: string;
      bindings: StackRoleBindings;
    }) => proxyApi.setProxyStackRoleBindings(appType, bindings),
    onSuccess: async (_data, variables) => {
      // 写入已确认的绑定：即使刷新失败，重开 Sheet 也不能从旧缓存起稿并覆盖它。
      queryClient.setQueryData<ProxyStack>(
        ["providers", variables.appType, "local", "stack"],
        (stack) =>
          stack ? { ...stack, roleBindings: variables.bindings } : stack,
      );
      // 等刷新结束再关闭 Sheet；候选和失效状态仍以服务端视图为准。
      await queryClient.invalidateQueries({
        queryKey: ["providers", variables.appType, "local"],
      });
      // 契约重写会清掉 `/model` 保存的选择，和添加聚合成员时一样提示重新选
      toast.success(t("provider.roleBindingsSaved"), {
        description: t("provider.stackReselectHint"),
        closeButton: true,
      });
    },
    onError: (error: unknown) => {
      if (isStackWriteError(error) && error.partial) {
        toast.warning(t("provider.stackPartial"), {
          description: error.message,
          closeButton: true,
        });
        return;
      }
      toast.error(
        t("provider.roleBindingsFailed", {
          error: extractErrorMessage(error),
        }),
      );
    },
    onSettled: (_data, error, variables) => {
      if (error) {
        queryClient.invalidateQueries({
          queryKey: ["providers", variables.appType, "local"],
        });
      }
    },
  });
}

/**
 * Codex 聚合的模型被路由供应商自己的模型目录挡住（routeOwnsCatalog）时，改用 CC Switch
 * 生成的目录。客户端只在启动时读模型目录，成功后提示重启；还剩别的提示照样弹出。
 */
export function useAdoptCodexStackCatalog(
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
) {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: () => proxyApi.adoptCodexStackCatalog(target),
    onSuccess: (notice) => {
      showDesktopRestartableToast({
        app: "codex",
        message: t("provider.adoptCatalogDone"),
        t,
        options: { closeButton: true },
        queryClient,
        requireRunning: false,
      });
      if (notice) {
        toast.warning(t(`provider.${notice}`), { closeButton: true });
      }
    },
    onError: (error: unknown) => {
      toast.error(
        t("provider.adoptCatalogFailed", {
          error: extractErrorMessage(error),
        }),
      );
    },
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: ["providers", "codex"] });
    },
  });
}

/**
 * 重启 Codex 的托管守护进程，让它重读模型目录。结束后重新查 Stack 名单：重启成功时
 * 「还在用旧模型列表」的提示随之消失。
 */
export function useRestartCodexAppServerDaemon(
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
) {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: () => proxyApi.restartCodexAppServerDaemon(target),
    onSuccess: (outcome) => {
      if (outcome === "notRunning") {
        toast.info(t("proxy.stackMode.codexStale.notRunning"), {
          closeButton: true,
        });
        return;
      }
      toast.success(t("proxy.stackMode.codexStale.restarted"), {
        closeButton: true,
      });
    },
    onError: (error: unknown) => {
      toast.error(
        t("proxy.stackMode.codexStale.failed", {
          error: extractErrorMessage(error),
        }),
      );
    },
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: ["providers", "codex"] });
    },
  });
}

/**
 * 关掉看不到进程时出的「Codex 可能还在用旧的」提示：后端记下现在这份，之后再变才提示。
 */
export function useAcknowledgeCodexStaleClients(
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
) {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: () => proxyApi.acknowledgeCodexStaleClients(target),
    onSettled: () => {
      queryClient.invalidateQueries({
        queryKey: ["providers", "codex", getManagementTargetKey(target)],
      });
    },
  });
}

// ========== 代理服务器控制 Hooks ==========

/**
 * 设置应用接管状态
 */
export function useSetProxyTakeoverForApp() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({
      appType,
      enabled,
      stack = false,
    }: {
      appType: string;
      enabled: boolean;
      stack?: boolean;
    }) => proxyApi.setProxyTakeoverForApp(appType, enabled, stack),
    onSuccess: (_data, variables) => {
      queryClient.invalidateQueries({
        queryKey: proxyKeys.takeoverStatus(),
      });
      // 进出路由模式会改「当前」显示的供应商（路由模式下是路由到的那家）。
      queryClient.invalidateQueries({
        queryKey: ["providers", variables.appType],
      });
    },
  });
}

// ========== v3+ 全局/应用级配置 Hooks ==========

/**
 * 获取全局代理配置
 */
export function useGlobalProxyConfig(
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
) {
  return useQuery({
    queryKey: proxyKeys.globalConfig(target),
    queryFn: () => proxyApi.getGlobalProxyConfig(target),
  });
}

/**
 * 更新全局代理配置
 */
export function useUpdateGlobalProxyConfig(
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
) {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: (config: GlobalProxyConfig) =>
      proxyApi.updateGlobalProxyConfig(config, target),
    onSuccess: () => {
      toast.success(t("proxy.settings.toast.saved"), { closeButton: true });
      queryClient.invalidateQueries({
        queryKey: proxyKeys.globalConfig(target),
      });
      queryClient.invalidateQueries({
        queryKey: proxyKeys.status(target),
      });
      if (target.type === "local") {
        queryClient.invalidateQueries({ queryKey: ["proxyConfig"] });
        queryClient.invalidateQueries({ queryKey: ["proxyStatus"] });
      }
    },
    onError: (error: Error) => {
      toast.error(
        t("proxy.settings.toast.saveFailed", { error: error.message }),
      );
    },
  });
}

/**
 * 获取客户端地址
 */
export function useProxyClientHost(
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
) {
  return useQuery({
    queryKey: [...proxyKeys.clientHost, getManagementTargetKey(target)],
    queryFn: () => proxyApi.getProxyClientHost(target),
    enabled: target.type === "local",
  });
}

/**
 * 保存客户端地址（后端会重写接上路由的客户端）
 */
export function useSetProxyClientHost(
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
) {
  const queryClient = useQueryClient();
  const { t } = useTranslation();

  return useMutation({
    mutationFn: (host: string) => proxyApi.setProxyClientHost(host, target),
    onSuccess: () => {
      toast.success(t("proxy.settings.toast.saved"), { closeButton: true });
    },
    onError: (error: Error) => {
      toast.error(
        t("proxy.settings.toast.saveFailed", { error: error.message }),
      );
    },
    // 重写失败时地址也已经存下了，两种情况都刷新
    onSettled: () => {
      queryClient.invalidateQueries({
        queryKey: [...proxyKeys.clientHost, getManagementTargetKey(target)],
      });
    },
  });
}

/**
 * 获取指定应用的代理配置
 */
export function useAppProxyConfig(
  appType: string,
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
  enabled = true,
) {
  return useQuery({
    queryKey: proxyKeys.appConfig(appType, target),
    queryFn: () => proxyApi.getProxyConfigForApp(appType, target),
    enabled: enabled && !!appType,
  });
}

/**
 * 获取指定应用启用远程路由的前置条件
 */
export function useRoutingAppPreflight(
  appType: string,
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
  enabled = true,
) {
  const targetKey = getManagementTargetKey(target);
  return useQuery({
    queryKey: ["routingAppPreflight", targetKey, appType],
    queryFn: () => proxyApi.preflightRoutingApp(appType, target),
    enabled: enabled && !!appType,
    staleTime: target.type === "remote" ? 10_000 : Infinity,
  });
}

/**
 * 更新指定应用的代理配置
 */
export function useUpdateAppProxyConfig(
  target: ManagementTarget = LOCAL_MANAGEMENT_TARGET,
) {
  const queryClient = useQueryClient();
  const { t } = useTranslation();
  const targetKey = getManagementTargetKey(target);

  return useMutation({
    mutationFn: (config: AppProxyConfig) =>
      proxyApi.updateProxyConfigForApp(config, target),
    onSuccess: (_, variables) => {
      toast.success(t("proxy.settings.toast.saved"), { closeButton: true });
      queryClient.invalidateQueries({
        queryKey: proxyKeys.appConfig(variables.appType, target),
      });
      queryClient.invalidateQueries({
        queryKey: ["routingAppPreflight", targetKey, variables.appType],
      });
      queryClient.invalidateQueries({
        queryKey: proxyKeys.status(target),
      });
      queryClient.invalidateQueries({
        queryKey: ["autoFailoverEnabled", targetKey, variables.appType],
      });
      if (target.type === "local") {
        queryClient.invalidateQueries({
          queryKey: ["autoFailoverEnabled", variables.appType],
        });
        queryClient.invalidateQueries({ queryKey: ["proxyConfig"] });
        queryClient.invalidateQueries({ queryKey: ["circuitBreakerConfig"] });
        queryClient.invalidateQueries({ queryKey: ["proxyStatus"] });
      }
    },
    onError: (error: Error) => {
      toast.error(
        t("proxy.settings.toast.saveFailed", { error: error.message }),
      );
    },
  });
}
