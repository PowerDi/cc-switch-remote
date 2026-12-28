import {
  useIsFetching,
  type QueryClient,
  useIsMutating,
  useMutation,
  useQuery,
  useQueryClient,
  keepPreviousData,
  skipToken,
} from "@tanstack/react-query";
import {
  skillsApi,
  type SkillBackupEntry,
  type DiscoverableSkill,
  type ImportSkillSelection,
  type InstalledSkill,
  type SkillRepo,
  type SkillDiscoveryResult,
  type SkillUpdateCheckResult,
  type SkillUpdateInfo,
  type SkillsShSearchResult,
} from "@/lib/api/skills";
import type { AppId } from "@/lib/api/types";
import { useCallback, useEffect } from "react";
import type { ManagementTarget } from "@/lib/api/remote";
import { useTargetCapability } from "@/hooks/useTargetCapability";
import {
  mergeImportedSkills,
  replaceRepoDiscovery,
  skillRepoConfigKey,
} from "@/hooks/useSkills.helpers";
import { readLocalCache, writeLocalCache } from "@/lib/localCache";
import { subscribeWindowFocus } from "@/lib/windowActivity";
import { runSequentialBulkAction } from "@/lib/utils/sequentialBulkAction";
import {
  useLatestTarget,
  useTargetQueryIdentityReset,
} from "@/hooks/useTargetQueryIdentityReset";

import {
  getManagementTargetKey as getTargetKey,
  LOCAL_MANAGEMENT_TARGET as LOCAL_TARGET,
} from "@/lib/managementTarget";

/**
 * 查询所有已安装的 Skills
 * 使用 staleTime: Infinity 实现首次进入使用缓存，只有刷新时才重新获取。
 * 不跨 query key 保留占位数据，避免切换管理目标时短暂显示另一目标的 Skill。
 */
export function useInstalledSkills(target: ManagementTarget = LOCAL_TARGET) {
  const targetKey = getTargetKey(target);
  const targetRef = useLatestTarget(target);
  const query = useQuery({
    queryKey: ["skills", "installed", targetKey],
    queryFn: () => skillsApi.getInstalled(targetRef.current),
    staleTime: Infinity,
  });
  useTargetQueryIdentityReset("skills", target, targetKey);
  return query;
}

export function useSkillBackups(target: ManagementTarget = LOCAL_TARGET) {
  const targetKey = getTargetKey(target);
  const targetRef = useLatestTarget(target);
  const query = useQuery({
    queryKey: ["skills", "backups", targetKey],
    queryFn: () => skillsApi.getBackups(targetRef.current),
    enabled: false,
  });
  useTargetQueryIdentityReset("skills", target, targetKey);
  return query;
}

export function useDeleteSkillBackup(target: ManagementTarget = LOCAL_TARGET) {
  const queryClient = useQueryClient();
  const targetKey = getTargetKey(target);
  return useMutation({
    mutationFn: (backupId: string) => skillsApi.deleteBackup(backupId, target),
    onSuccess: (_result, backupId) => {
      queryClient.setQueryData<SkillBackupEntry[]>(
        ["skills", "backups", targetKey],
        (oldData) => oldData?.filter((backup) => backup.backupId !== backupId),
      );
    },
    onSettled: () =>
      queryClient.invalidateQueries({
        queryKey: ["skills", "backups", targetKey],
      }),
  });
}

/**
 * 发现可安装的 Skills（从仓库获取）
 * 使用 staleTime: Infinity 实现首次进入使用缓存，只有刷新时才重新获取。
 * 不跨 query key 保留占位数据，避免切换管理目标时短暂显示另一目标的 Skill。
 */
const DISCOVER_CACHE_KEY = "skills.discoverable.v1";
const DISCOVERABLE_QUERY_KEY = ["skills", "discoverable", "local"];
const DEFAULT_REPO_HOST = "github.com";
type CachedSkillDiscovery = SkillDiscoveryResult & { repoConfig?: string };
// 导入本地 Skill 或增删仓库令牌后置位：下一次挂载发现列表时拉一次最新结果
let discoverNeedsRefresh = false;
// 下一次发现绕过后端按仓库的缓存（只有手动刷新会置位）
let discoverForceNext = false;
// 按仓库改过缓存或变更令牌就加一：被取消的旧请求晚到时不能再覆盖本地缓存
let discoverGeneration = 0;
// 凭据变更代次：防止令牌删改前发起的单仓发现把旧身份读到的私有结果写回缓存
let discoverTokenEpoch = 0;

function syncSentinelRepoBranches(queryClient: QueryClient, targetKey: string) {
  const repos = queryClient.getQueryData<SkillRepo[]>([
    "skills",
    "repos",
    targetKey,
  ]);
  if (
    repos?.some((repo) => !repo.branch || repo.branch.toUpperCase() === "HEAD")
  ) {
    void queryClient.invalidateQueries({
      queryKey: ["skills", "repos", targetKey],
    });
  }
}

function useDiscoverableQuery<T>(
  target: ManagementTarget,
  select: (result: SkillDiscoveryResult) => T,
) {
  const queryClient = useQueryClient();
  const targetKey = getTargetKey(target);
  const targetRef = useLatestTarget(target);
  useTargetQueryIdentityReset("skills", target, targetKey);
  const local = target.type === "local";
  return useQuery({
    queryKey: ["skills", "discoverable", targetKey],
    queryFn: async ({ signal }) => {
      if (!local) {
        const result = await skillsApi.discoverAvailable(
          false,
          targetRef.current,
        );
        if (!signal.aborted) syncSentinelRepoBranches(queryClient, targetKey);
        return result;
      }
      const force = discoverForceNext;
      discoverForceNext = false;
      const generation = discoverGeneration;
      const repoConfig = skillRepoConfigKey(await skillsApi.getRepos());
      signal.throwIfAborted();
      const cached = readLocalCache<CachedSkillDiscovery>(DISCOVER_CACHE_KEY);
      if (
        !force &&
        !discoverNeedsRefresh &&
        cached?.repoConfig === repoConfig
      ) {
        return cached;
      }
      const result = await skillsApi.discoverAvailable(force);
      if (!signal.aborted && generation === discoverGeneration) {
        discoverNeedsRefresh = false;
        writeLocalCache(DISCOVER_CACHE_KEY, { ...result, repoConfig });
      }
      if (!signal.aborted) syncSentinelRepoBranches(queryClient, targetKey);
      return result;
    },
    // 切回本机时观察器可能没有重新挂载，也要校验仓库配置。
    staleTime: local ? 0 : Infinity,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
    initialData: () =>
      local
        ? readLocalCache<SkillDiscoveryResult>(DISCOVER_CACHE_KEY)
        : undefined,
    // 恢复数据库时查询可能尚未创建，invalidateQueries 无法作废 localStorage。
    // 每次挂载都检查本地仓库表，仅配置变化（或显式失效）才执行远端发现。
    select,
  });
}

export function useDiscoverableSkills(target: ManagementTarget = LOCAL_TARGET) {
  return useDiscoverableQuery(target, selectDiscoveredSkills);
}

/**
 * 订阅发现查询的加载态，不挂载查询本身（避免停在「已安装」时触发首次拉仓库）。
 */
export function useIsFetchingDiscoverableSkills(
  target: ManagementTarget = LOCAL_TARGET,
) {
  return (
    useIsFetching({
      queryKey: ["skills", "discoverable", getTargetKey(target)],
      exact: true,
    }) > 0
  );
}

/**
 * 手动刷新发现列表：绕过缓存 TTL，后端仍按 commit SHA 跳过未变化的归档。
 */
export function useRefreshDiscoverableSkills(
  target: ManagementTarget = LOCAL_TARGET,
) {
  const targetKey = getTargetKey(target);
  const queryClient = useQueryClient();
  return useCallback(() => {
    if (targetKey === "local") discoverForceNext = true;
    return queryClient.refetchQueries({
      queryKey: ["skills", "discoverable", targetKey],
      exact: true,
    });
  }, [queryClient, targetKey]);
}

/**
 * 手动刷新仓库列表缓存，不挂载 useSkillRepos 查询本身。
 */
export function useRefreshSkillRepos(target: ManagementTarget = LOCAL_TARGET) {
  const targetKey = getTargetKey(target);
  const queryClient = useQueryClient();
  return useCallback(
    () =>
      queryClient.refetchQueries({
        queryKey: ["skills", "repos", targetKey],
        exact: true,
      }),
    [queryClient, targetKey],
  );
}

/**
 * 只改发现缓存里一个仓库的部分（next 不传就是删掉这个仓库）。
 * 先取消进行中的整体发现：它读的是改动前的仓库表，晚到会把这次改动盖掉。
 */
async function patchRepoDiscovery(
  queryClient: QueryClient,
  repo: { owner: string; name: string },
  next?: SkillDiscoveryResult,
) {
  await queryClient.cancelQueries({
    queryKey: DISCOVERABLE_QUERY_KEY,
    exact: true,
  });
  // 还没有任何发现结果（首次发现被上面取消了，或压根没开始）：没有底可以
  // 打补丁，重新整体发现一次，此时读到的仓库表已包含这次改动
  if (!queryClient.getQueryData(DISCOVERABLE_QUERY_KEY)) {
    void queryClient.invalidateQueries({
      queryKey: DISCOVERABLE_QUERY_KEY,
      exact: true,
    });
    return;
  }
  discoverGeneration += 1;
  const updated = queryClient.setQueryData<SkillDiscoveryResult>(
    DISCOVERABLE_QUERY_KEY,
    (old) => replaceRepoDiscovery(old, repo, next),
  );
  if (updated) writeLocalCache(DISCOVER_CACHE_KEY, updated);
}

// 同一仓库的增删改各记一个序号：单仓库发现要下载归档，期间如果又停用 /
// 删除 / 改了分支或改了令牌，晚到的旧结果不能再写回缓存
const repoMutationSeq = new Map<string, number>();
const nextRepoMutation = (repo: { owner: string; name: string }) => {
  const key = `${repo.owner}/${repo.name}`;
  const seq = (repoMutationSeq.get(key) ?? 0) + 1;
  repoMutationSeq.set(key, seq);
  return { key, seq, tokenEpoch: discoverTokenEpoch };
};
const isLatestRepoMutation = (ctx?: {
  key: string;
  seq: number;
  tokenEpoch: number;
}) =>
  !!ctx &&
  repoMutationSeq.get(ctx.key) === ctx.seq &&
  ctx.tokenEpoch === discoverTokenEpoch;

const selectDiscoveredSkills = (result: SkillDiscoveryResult) => result.skills;
const selectDiscoveryFailures = (result: SkillDiscoveryResult) =>
  result.failures;

/**
 * 发现时没读到的仓库（和 useDiscoverableSkills 共用一次请求）
 */
export function useDiscoverableSkillsFailures(
  target: ManagementTarget = LOCAL_TARGET,
) {
  return useDiscoverableQuery(target, selectDiscoveryFailures);
}

/**
 * 安装 Skill
 * 成功后先合并缓存，并在结束后刷新权威列表
 */
export function useInstallSkill(target: ManagementTarget = LOCAL_TARGET) {
  const queryClient = useQueryClient();
  const targetKey = getTargetKey(target);
  return useMutation({
    mutationFn: ({
      skill,
      currentApp,
    }: {
      skill: DiscoverableSkill;
      currentApp: AppId;
    }) => skillsApi.installUnified(skill, currentApp, target),
    onSuccess: (installedSkill) => {
      // v4 derives installed status from this target's installed list, not
      // from discovery metadata (which also carries repository failures).
      queryClient.setQueryData<InstalledSkill[]>(
        ["skills", "installed", targetKey],
        (oldData) => mergeImportedSkills(oldData, [installedSkill]),
      );
    },
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({
          queryKey: ["skills", "installed", targetKey],
        }),
        queryClient.invalidateQueries({
          queryKey: ["skills", "unmanaged", targetKey],
        }),
      ]),
  });
}

/**
 * 卸载 Skill
 * 成功后直接更新缓存，不触发重新加载/刷新
 */
export function useUninstallSkill(target: ManagementTarget = LOCAL_TARGET) {
  const queryClient = useQueryClient();
  const targetKey = getTargetKey(target);
  return useMutation({
    mutationFn: (id: string) => skillsApi.uninstallUnified(id, target),
    onSuccess: (_result, id) => {
      // 直接更新 installed 缓存，移除该 skill
      queryClient.setQueryData<InstalledSkill[]>(
        ["skills", "installed", targetKey],
        (oldData) => {
          if (!oldData) return oldData;
          return oldData.filter((s) => s.id !== id);
        },
      );

      // A completed update check may still contain this Skill. Remove it so
      // Update All cannot target an ID that was just uninstalled.
      queryClient.setQueryData<SkillUpdateCheckResult>(
        ["skills", "updates", targetKey],
        (oldData) =>
          oldData && {
            ...oldData,
            updates: oldData.updates.filter((update) => update.id !== id),
          },
      );
    },
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({
          queryKey: ["skills", "backups", targetKey],
        }),
        queryClient.invalidateQueries({
          queryKey: ["skills", "unmanaged", targetKey],
        }),
      ]),
  });
}

/**
 * 主副本已经不在的 Skill（ID）。key 挂在 installed 下面：安装、恢复、导入等让列表失效时，
 * 这里跟着重查。Query 自带的回焦刷新只在窗口隐藏过才触发，所以另外订阅窗口焦点：
 * 在文件管理器里删完文件切回来就能看到。
 */
export function useMissingSkills(target: ManagementTarget = LOCAL_TARGET) {
  const queryClient = useQueryClient();
  const targetKey = getTargetKey(target);
  const targetRef = useLatestTarget(target);
  const supported = useTargetCapability(target, "skills-missing");
  const queryKey = ["skills", "installed", targetKey, "missing"] as const;
  useEffect(
    () =>
      subscribeWindowFocus(() => {
        if (!supported) return;
        void queryClient.invalidateQueries({ queryKey });
      }),
    [queryClient, queryKey[2], supported],
  );
  useTargetQueryIdentityReset("skills", target, targetKey);
  return useQuery({
    queryKey,
    queryFn: () => skillsApi.getMissing(targetRef.current),
    enabled: supported,
  });
}

export function useRemoveMissingSkills(
  target: ManagementTarget = LOCAL_TARGET,
) {
  const queryClient = useQueryClient();
  const targetKey = getTargetKey(target);
  return useMutation({
    mutationFn: (ids: string[]) => skillsApi.removeMissing(ids, target),
    onSuccess: (removed) => {
      // 检查更新会把缺文件的也列为可更新；不清掉的话，重新安装后会显示假的更新
      queryClient.setQueryData<SkillUpdateCheckResult>(
        ["skills", "updates", targetKey],
        (oldData) =>
          oldData && {
            ...oldData,
            updates: oldData.updates.filter(
              (update) => !removed.includes(update.id),
            ),
          },
      );
    },
    // 中途失败也可能已经移除了一部分；应用目录里留下的副本会变成「未管理」
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({
          queryKey: ["skills", "installed", targetKey],
        }),
        queryClient.invalidateQueries({
          queryKey: ["skills", "unmanaged", targetKey],
        }),
      ]),
  });
}

export function useRestoreSkillBackup(target: ManagementTarget = LOCAL_TARGET) {
  const queryClient = useQueryClient();
  const targetKey = getTargetKey(target);
  return useMutation({
    mutationFn: ({
      backupId,
      currentApp,
    }: {
      backupId: string;
      currentApp: AppId;
    }) => skillsApi.restoreBackup(backupId, currentApp, target),
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({
          queryKey: ["skills", "installed", targetKey],
        }),
        queryClient.invalidateQueries({
          queryKey: ["skills", "backups", targetKey],
        }),
      ]),
  });
}

/**
 * 切换 Skill 在特定应用的启用状态
 */
export function useToggleSkillApp(target: ManagementTarget = LOCAL_TARGET) {
  const queryClient = useQueryClient();
  const targetKey = getTargetKey(target);
  return useMutation({
    mutationFn: ({
      id,
      app,
      enabled,
    }: {
      id: string;
      app: AppId;
      enabled: boolean;
    }) => skillsApi.toggleApp(id, app, enabled, target),
    // 乐观更新：点了格子立刻翻过来，不等写完再刷新；失败时回滚
    onMutate: async ({ id, app, enabled }) => {
      const key = ["skills", "installed", targetKey];
      await queryClient.cancelQueries({ queryKey: key });
      const previous = queryClient.getQueryData<InstalledSkill[]>(key);
      if (previous) {
        queryClient.setQueryData<InstalledSkill[]>(
          key,
          previous.map((skill) =>
            skill.id === id
              ? { ...skill, apps: { ...skill.apps, [app]: enabled } }
              : skill,
          ),
        );
      }
      return { previous };
    },
    onError: (_error, _vars, context) => {
      if (context?.previous) {
        queryClient.setQueryData(
          ["skills", "installed", targetKey],
          context.previous,
        );
      }
    },
    onSuccess: () =>
      queryClient.invalidateQueries({
        queryKey: ["skills", "installed", targetKey],
      }),
  });
}

/** Toggle multiple Skills serially because each operation writes app files. */
export function useBulkToggleSkillApp(target: ManagementTarget = LOCAL_TARGET) {
  const queryClient = useQueryClient();
  const targetKey = getTargetKey(target);
  return useMutation({
    mutationFn: ({
      ids,
      app,
      enabled,
    }: {
      ids: string[];
      app: AppId;
      enabled: boolean;
    }) =>
      runSequentialBulkAction(ids, (id) =>
        skillsApi.toggleApp(id, app, enabled, target),
      ),
    onSettled: () =>
      queryClient.invalidateQueries({
        queryKey: ["skills", "installed", targetKey],
      }),
  });
}

/**
 * 扫描未管理的 Skills
 *
 * - 传 { enabled: true }（Skill 面板挂载时）会在进入页面时自动静默扫描一次，
 *   30s 内复用结果，避免来回切页时重复磁盘 IO。
 * - 默认 enabled: false：仅订阅共享缓存（如顶栏「导入」按钮的绿点提示），
 *   不主动触发扫描。两者共用同一 queryKey，面板扫描完成后绿点会自动亮起。
 */
export function useScanUnmanagedSkills(
  target: ManagementTarget = LOCAL_TARGET,
  options?: { enabled?: boolean },
) {
  const targetKey = getTargetKey(target);
  const targetRef = useLatestTarget(target);
  const query = useQuery({
    queryKey: ["skills", "unmanaged", targetKey],
    queryFn: () => skillsApi.scanUnmanaged(targetRef.current),
    enabled: options?.enabled ?? false,
    staleTime: 30 * 1000,
  });
  useTargetQueryIdentityReset("skills", target, targetKey);
  return query;
}

/**
 * 从应用目录导入 Skills
 * 成功后直接更新缓存，不触发重新加载/刷新
 */
export function useImportSkillsFromApps(
  target: ManagementTarget = LOCAL_TARGET,
) {
  const queryClient = useQueryClient();
  const targetKey = getTargetKey(target);
  return useMutation({
    mutationFn: (imports: ImportSkillSelection[]) =>
      skillsApi.importFromApps(imports, target),
    onSuccess: (importedSkills) => {
      // 直接更新 installed 缓存
      queryClient.setQueryData<InstalledSkill[]>(
        ["skills", "installed", targetKey],
        (oldData) => mergeImportedSkills(oldData, importedSkills),
      );
    },
    // Import may persist Skills or auto-discovered repositories before a
    // later item fails, so refresh every affected authoritative collection.
    // 只等导入弹窗关心的两个列表：mutation 要等 onSettled 返回的 Promise
    // 才结束，「发现」重拉要从 GitHub 下载仓库，等它会让弹窗一直锁着（#7994）
    onSettled: () => {
      if (target.type === "local") {
        discoverNeedsRefresh = true;
        discoverGeneration += 1;
      }
      void queryClient.invalidateQueries({
        queryKey: ["skills", "repos", targetKey],
      });
      void queryClient.invalidateQueries({
        queryKey: ["skills", "discoverable", targetKey],
      });
      return Promise.all([
        queryClient.invalidateQueries({
          queryKey: ["skills", "installed", targetKey],
        }),
        queryClient.invalidateQueries({
          queryKey: ["skills", "unmanaged", targetKey],
        }),
      ]);
    },
  });
}

/**
 * 获取仓库列表
 */
export function useSkillRepos(target: ManagementTarget = LOCAL_TARGET) {
  const targetKey = getTargetKey(target);
  const targetRef = useLatestTarget(target);
  const query = useQuery({
    queryKey: ["skills", "repos", targetKey],
    queryFn: () => skillsApi.getRepos(targetRef.current),
  });
  useTargetQueryIdentityReset("skills", target, targetKey);
  return query;
}

// helper 只支持完整发现。仓库写入后刷新当前主机，不调用本机单仓发现。
async function refreshRemoteRepos(client: QueryClient, targetKey: string) {
  await client.cancelQueries({
    queryKey: ["skills", "discoverable", targetKey],
  });
  await Promise.all(
    ["repos", "discoverable"].map((key) =>
      client.invalidateQueries({ queryKey: ["skills", key, targetKey] }),
    ),
  );
}

/**
 * 添加仓库
 */
export function useAddSkillRepo(target: ManagementTarget = LOCAL_TARGET) {
  const targetKey = getTargetKey(target);
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (repo: SkillRepo) => {
      await skillsApi.addRepo(repo, target);
      if (target.type === "remote") {
        await refreshRemoteRepos(queryClient, targetKey);
        const state = queryClient.getQueryState<SkillDiscoveryResult>([
          "skills",
          "discoverable",
          targetKey,
        ]);
        if (!state?.data || state.isInvalidated || state.status !== "success")
          return null;
        // 只报告本次添加的仓库，其他仓库的失败留在仓库列表。
        return {
          skills: state.data.skills.filter(
            (skill) =>
              skill.repoOwner === repo.owner && skill.repoName === repo.name,
          ),
          failures: state.data.failures.filter(
            (f) => f.owner === repo.owner && f.name === repo.name,
          ),
        };
      }
      // 写库后马上刷新仓库列表：勾选框读的是它，不能等下面的归档下载完
      void queryClient.invalidateQueries({
        queryKey: ["skills", "repos", targetKey],
      });
      if (!repo.enabled) return { skills: [], failures: [] };
      try {
        const result = await skillsApi.discoverRepo(repo.owner, repo.name);
        if (!repo.branch || repo.branch.toUpperCase() === "HEAD") {
          void queryClient.invalidateQueries({
            queryKey: ["skills", "repos", targetKey],
          });
        }
        return result;
      } catch (error) {
        console.error("[useAddSkillRepo] discover repo failed", error);
        return null;
      }
    },
    onMutate: (repo) =>
      target.type === "local" ? nextRepoMutation(repo) : undefined,
    onSuccess: async (discovery, repo, ctx) => {
      if (target.type === "remote" || !isLatestRepoMutation(ctx)) return;
      if (discovery) {
        await patchRepoDiscovery(queryClient, repo, discovery);
      } else {
        void queryClient.invalidateQueries({
          queryKey: DISCOVERABLE_QUERY_KEY,
        });
      }
    },
  });
}

const REPO_TOKENS_QUERY_KEY = ["skills", "repoTokens", "local"];

/**
 * 设置了访问令牌的主机（#9666）
 */
export function useSkillRepoTokens(enabled = true) {
  return useQuery({
    enabled,
    queryKey: enabled
      ? REPO_TOKENS_QUERY_KEY
      : ["skills", "repoTokens", "disabled"],
    queryFn: enabled ? () => skillsApi.getRepoTokens() : skipToken,
  });
}

/**
 * 保存或删除一台主机的访问令牌。
 *
 * 成功后重新发现一次：后端只缓存读成功的仓库，之前因为没令牌读不到的会重新下载，
 * 读成功过的仍走缓存，不会把所有仓库再下一遍。
 */
export function useSkillRepoTokenActions() {
  const queryClient = useQueryClient();
  const onSuccess = async (host: string) => {
    discoverNeedsRefresh = true;
    discoverGeneration += 1;
    discoverTokenEpoch += 1;
    await queryClient.cancelQueries({
      queryKey: DISCOVERABLE_QUERY_KEY,
      exact: true,
    });
    const dropHost = (result: SkillDiscoveryResult): SkillDiscoveryResult => ({
      skills: result.skills.filter(
        (skill) => (skill.repoHost || DEFAULT_REPO_HOST) !== host,
      ),
      failures: result.failures,
    });
    const scrubbed = queryClient.setQueryData<SkillDiscoveryResult>(
      DISCOVERABLE_QUERY_KEY,
      (old) => (old ? dropHost(old) : old),
    );
    if (scrubbed) {
      writeLocalCache(DISCOVER_CACHE_KEY, scrubbed);
    } else {
      const stored = readLocalCache<SkillDiscoveryResult>(DISCOVER_CACHE_KEY);
      if (stored) writeLocalCache(DISCOVER_CACHE_KEY, dropHost(stored));
    }
    void queryClient.invalidateQueries({ queryKey: REPO_TOKENS_QUERY_KEY });
    void queryClient.invalidateQueries({
      queryKey: DISCOVERABLE_QUERY_KEY,
      exact: true,
    });
  };
  const setToken = useMutation({
    mutationFn: ({ host, token }: { host: string; token: string }) =>
      skillsApi.setRepoToken(host, token),
    onSuccess,
  });
  const deleteToken = useMutation({
    mutationFn: (host: string) => skillsApi.deleteRepoToken(host),
    onSuccess,
  });
  return {
    setToken: (host: string, token: string) =>
      setToken.mutateAsync({ host, token }),
    deleteToken: (host: string) => deleteToken.mutateAsync(host),
  };
}

/**
 * 删除仓库
 */
export function useRemoveSkillRepo(target: ManagementTarget = LOCAL_TARGET) {
  const targetKey = getTargetKey(target);
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ owner, name }: { owner: string; name: string }) =>
      skillsApi.removeRepo(owner, name, target),
    onMutate: (repo) =>
      target.type === "local" ? nextRepoMutation(repo) : undefined,
    onSuccess: async (_result, repo, ctx) => {
      if (target.type === "remote") {
        return refreshRemoteRepos(queryClient, targetKey);
      }
      void queryClient.invalidateQueries({
        queryKey: ["skills", "repos", targetKey],
      });
      if (!isLatestRepoMutation(ctx)) return;
      await patchRepoDiscovery(queryClient, repo);
    },
  });
}

/**
 * 从 ZIP 文件安装 Skills
 * 成功后先合并缓存，并在结束后刷新权威列表
 */
export function useInstallSkillsFromZip() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      filePath,
      currentApp,
    }: {
      filePath: string;
      currentApp: AppId;
    }) => skillsApi.installFromZip(filePath, currentApp),
    onSuccess: (result) => {
      queryClient.setQueryData<InstalledSkill[]>(
        ["skills", "installed", "local"],
        (oldData) => mergeImportedSkills(oldData, result.installed),
      );
    },
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({
          queryKey: ["skills", "installed", "local"],
        }),
        queryClient.invalidateQueries({
          queryKey: ["skills", "unmanaged", "local"],
        }),
      ]),
  });
}

// ========== 更新检测 ==========

/**
 * 检查 Skills 更新（手动触发）；结果里带着没读到的仓库
 */
export function useCheckSkillUpdates(target: ManagementTarget = LOCAL_TARGET) {
  const targetKey = getTargetKey(target);
  const targetRef = useLatestTarget(target);
  const query = useQuery({
    queryKey: ["skills", "updates", targetKey],
    queryFn: () => skillsApi.checkUpdates(undefined, targetRef.current),
    enabled: false,
    staleTime: 5 * 60 * 1000,
  });
  useTargetQueryIdentityReset("skills", target, targetKey);
  return query;
}

export function useCheckSelectedSkillUpdates(
  target: ManagementTarget = LOCAL_TARGET,
) {
  const queryClient = useQueryClient();
  const targetKey = getTargetKey(target);
  const supported = useTargetCapability(target, "skills-selected-update");
  const updatesKey = ["skills", "updates", targetKey];
  const mutation = useMutation({
    mutationFn: (ids: string[]) => skillsApi.checkUpdates(ids, target),
    onSuccess: (checked, ids) => {
      const checkedRepos = new Set(
        queryClient
          .getQueryData<InstalledSkill[]>(["skills", "installed", targetKey])
          ?.filter(({ id }) => ids.includes(id))
          .map(({ repoOwner, repoName }) => `${repoOwner}/${repoName}`),
      );
      queryClient.setQueryData<SkillUpdateCheckResult>(
        updatesKey,
        (known) => ({
          updates: [
            ...(known?.updates ?? []).filter(({ id }) => !ids.includes(id)),
            ...checked.updates,
          ],
          failures: [
            ...(known?.failures ?? []).filter(
              ({ owner, name }) => !checkedRepos.has(`${owner}/${name}`),
            ),
            ...checked.failures,
          ],
        }),
        {
          updatedAt: queryClient.getQueryState(updatesKey)?.dataUpdatedAt ?? 0,
        },
      );
    },
  });
  return { ...mutation, supported };
}

/**
 * 更新单个 Skill
 */
export function useUpdateSkill(target: ManagementTarget = LOCAL_TARGET) {
  const queryClient = useQueryClient();
  const targetKey = getTargetKey(target);
  return useMutation({
    mutationFn: (id: string) => skillsApi.updateSkill(id, target),
    onSuccess: (updatedSkill) => {
      queryClient.setQueryData<InstalledSkill[]>(
        ["skills", "installed", targetKey],
        (oldData) => {
          if (!oldData) return [updatedSkill];
          return oldData.map((s) =>
            s.id === updatedSkill.id ? updatedSkill : s,
          );
        },
      );
      queryClient.setQueryData<SkillUpdateCheckResult>(
        ["skills", "updates", targetKey],
        (oldData) => {
          if (!oldData) return oldData;
          return {
            ...oldData,
            updates: oldData.updates.filter((u) => u.id !== updatedSkill.id),
          };
        },
      );
    },
    // Updating creates an uninstall-style backup before replacing SSOT files;
    // refresh even when replacement or persistence fails later.
    // 更新会重新下载文件，原来缺文件的不再缺。
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({
          queryKey: ["skills", "backups", targetKey],
        }),
        queryClient.invalidateQueries({
          queryKey: ["skills", "installed", targetKey, "missing"],
        }),
      ]),
  });
}

// ========== skills.sh 搜索 ==========

/**
 * 搜索 skills.sh 公共目录
 * 同一查询 5 分钟内直接复用缓存，换查询时先保留上一次结果直到新结果返回
 */
export function useSearchSkillsSh(
  query: string,
  limit: number,
  target: ManagementTarget = LOCAL_TARGET,
) {
  const local = target.type === "local";
  return useQuery({
    queryKey: ["skills", "skillssh", getTargetKey(target), query, limit],
    queryFn: local ? () => skillsApi.searchSkillsSh(query, limit) : skipToken,
    enabled: local && query.length >= 2,
    staleTime: 5 * 60 * 1000,
    placeholderData: local ? keepPreviousData : undefined,
  });
}

// ========== 辅助类型 ==========

export type {
  InstalledSkill,
  DiscoverableSkill,
  ImportSkillSelection,
  SkillBackupEntry,
  SkillUpdateInfo,
  SkillsShSearchResult,
  AppId,
};

/**
 * 立即重新同步：按开关和当前同步方式把 Skill 重新投影到各应用目录
 */
export function useResyncSkillsToApps() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationKey: ["skills", "resync"],
    mutationFn: () => skillsApi.resyncToApps(),
    onSettled: () =>
      queryClient.invalidateQueries({
        queryKey: ["skills", "installed", "local"],
      }),
  });
}

/**
 * CC Switch 目录下放 Skill 主副本的真实路径（改过配置目录就是改后的）
 */
export function useCcSwitchSkillsDir(enabled = true) {
  return useQuery({
    queryKey: ["skills", "ccSwitchDir"],
    queryFn: () => skillsApi.getCcSwitchSkillsDir(),
    enabled,
    staleTime: Infinity,
  });
}

export function useIsResyncingSkills() {
  return useIsMutating({ mutationKey: ["skills", "resync"] }) > 0;
}

export function useRefreshLocalSkillMetadata(enabled = true) {
  const queryClient = useQueryClient();
  return useQuery({
    enabled,
    queryKey: ["skills", "localMetadataRefresh", "local"],
    queryFn: !enabled
      ? skipToken
      : async () => {
          const refreshed = await skillsApi.refreshLocalMetadata();
          if (refreshed > 0) {
            await queryClient.invalidateQueries({
              queryKey: ["skills", "installed", "local"],
            });
          }
          return refreshed;
        },
    staleTime: Infinity,
    retry: false,
  });
}
