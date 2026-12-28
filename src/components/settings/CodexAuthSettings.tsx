import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import type { SettingsFormState } from "@/hooks/useSettings";
import type { Settings } from "@/types";
import { SettingsSwitchRow } from "@/components/settings/SettingsLayout";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { settingsApi } from "@/lib/api";
import type { ManagementTarget } from "@/lib/api";
import { LOCAL_MANAGEMENT_TARGET } from "@/lib/managementTarget";
import { formatBytes } from "@/components/settings/BackupStorageSection";
import { CodexQuotaProtectionSettings } from "./CodexQuotaProtectionSettings";

type CodexAuthSettingsState = Settings | SettingsFormState;

interface CodexAuthSettingsProps<TSettings extends CodexAuthSettingsState> {
  settings: TSettings;
  /** 管理目标：默认本机；远端目标时不读本机迁移备份、不跑本机还原 */
  target?: ManagementTarget;
  /** 返回 false（或 resolve 为 false）表示保存失败；其余返回值视为成功 */
  onChange: (
    updates: Partial<TSettings>,
  ) => void | boolean | Promise<void | boolean>;
  /** 已保存的 Codex 配置目录覆盖（不是输入框里的草稿）：变了就重读会话压缩状态 */
  codexConfigDir?: string;
}

export function CodexAuthSettings<TSettings extends CodexAuthSettingsState>({
  settings,
  target = LOCAL_MANAGEMENT_TARGET,
  onChange,
  codexConfigDir,
}: CodexAuthSettingsProps<TSettings>) {
  const { t } = useTranslation();
  const [showEnableConfirm, setShowEnableConfirm] = useState(false);
  const [showDisableConfirm, setShowDisableConfirm] = useState(false);
  const [hasUnifyBackup, setHasUnifyBackup] = useState(false);
  // 会话压缩开关以 config.toml 为准，不走设置表单的自动保存
  const [sessionCompression, setSessionCompression] = useState(false);
  const [sessionCompressionSaving, setSessionCompressionSaving] =
    useState(false);
  const [sessionsBytes, setSessionsBytes] = useState<number | null>(null);

  // 后端按已保存的目录读写 config.toml，同页保存新目录后要跟着重读
  useEffect(() => {
    let cancelled = false;
    setSessionsBytes(null);
    setSessionCompression(false);
    if (target.type === "remote") return;
    void settingsApi
      .getCodexSessionCompression()
      .catch(() => false)
      .then((enabled) => {
        if (!cancelled) setSessionCompression(enabled);
      });
    void settingsApi
      .getCodexSessionsDiskUsage()
      .catch(() => null)
      .then((bytes) => {
        if (!cancelled) setSessionsBytes(bytes);
      });
    return () => {
      cancelled = true;
    };
  }, [codexConfigDir, target.type]);

  const handleSessionCompressionChange = async (checked: boolean) => {
    if (target.type !== "local") return;
    setSessionCompressionSaving(true);
    try {
      setSessionCompression(
        await settingsApi.setCodexSessionCompression(checked),
      );
    } catch (error) {
      console.error("Failed to toggle codex session compression:", error);
      toast.error(t("settings.codexSessionCompressionFailed"));
    } finally {
      setSessionCompressionSaving(false);
    }
  };

  const handleUnifyHistoryChange = (checked: boolean) => {
    if (checked) {
      setShowEnableConfirm(true);
      return;
    }
    if (target.type === "remote") {
      // 备份是远端主机上的东西，本机探测不到，也不该在本机跑还原
      setHasUnifyBackup(false);
      setShowDisableConfirm(true);
      return;
    }
    // 先探测有无迁移备份，决定关闭弹窗是否提供"恢复备份"勾选
    void settingsApi
      .hasCodexUnifyHistoryBackup()
      .catch(() => false)
      .then((hasBackup) => {
        setHasUnifyBackup(hasBackup);
        setShowDisableConfirm(true);
      });
  };

  const handleEnableConfirm = (migrateExisting: boolean) => {
    setShowEnableConfirm(false);
    void onChange({
      unifyCodexSessionHistory: true,
      unifyCodexMigrateExisting: migrateExisting,
    } as Partial<TSettings>);
  };

  // 备份探测可能落后于正在后台进行的迁移（刚勾选迁入就立刻关闭时，
  // 备份尚未产出）。只要本轮勾选过"迁入既有会话"，就必须提供恢复入口；
  // 真正有没有账本交给后端 restore 的 skippedReason 判定。
  const showRestoreOption =
    target.type === "local" &&
    (hasUnifyBackup || (settings.unifyCodexMigrateExisting ?? false));

  const handleDisableConfirm = async (restoreBackup: boolean) => {
    setShowDisableConfirm(false);
    const saved = await onChange({
      unifyCodexSessionHistory: false,
      unifyCodexMigrateExisting: false,
    } as Partial<TSettings>);
    // 关闭保存失败时绝不还原：否则开关仍开着（live 仍统一路由），
    // 已迁移会话却被翻回 openai 桶，历史被拆成两半。
    if (saved === false) return;
    // 不再以探测结果短路：还原命令会在迁移锁上排队，等到迁移落盘后
    // 拿到完整账本；确实无账本时由 skippedReason 提示。
    if (!restoreBackup || target.type === "remote") return;
    try {
      const result = await settingsApi.restoreCodexUnifiedHistory();
      if (result.skippedReason) {
        // unify_toggle_on：还原排队期间开关被重新开启，后端拒绝还原
        toast.info(
          result.skippedReason === "unify_toggle_on"
            ? t("settings.unifyCodexHistoryRestoreSkippedToggleOn")
            : t("settings.unifyCodexHistoryRestoreNothing"),
        );
        return;
      }
      toast.success(
        t("settings.unifyCodexHistoryRestoreCompleted", {
          files: result.restoredJsonlFiles,
          rows: result.restoredStateRows,
        }),
      );
    } catch (error) {
      console.error("Failed to restore codex unified history:", error);
      toast.error(t("settings.unifyCodexHistoryRestoreFailed"));
    }
  };

  // 设置 → 应用配置 → Codex 卡片里的认证、额度与会话设置
  // 经典子 agent 开关在 Codex 聚合页签的「聚合设置」里。
  return (
    <>
      {target.type === "local" && (
        <CodexQuotaProtectionSettings
          settings={settings}
          onChange={(updates) => onChange(updates as Partial<TSettings>)}
        />
      )}
      <SettingsSwitchRow
        label={t("settings.preserveCodexOfficialAuthOnSwitch")}
        help={{
          title: t("settings.preserveCodexOfficialAuthOnSwitch"),
          body: t("settings.preserveCodexOfficialAuthOnSwitchDescription"),
        }}
        checked={settings.preserveCodexOfficialAuthOnSwitch ?? false}
        onCheckedChange={(value) =>
          onChange({
            preserveCodexOfficialAuthOnSwitch: value,
          } as Partial<TSettings>)
        }
      />

      <SettingsSwitchRow
        label={t("settings.unifyCodexSessionHistory")}
        help={{
          title: t("settings.unifyCodexSessionHistory"),
          body: t("settings.unifyCodexSessionHistoryDescription"),
        }}
        checked={settings.unifyCodexSessionHistory ?? false}
        onCheckedChange={handleUnifyHistoryChange}
      />

      {target.type === "local" && (
        <SettingsSwitchRow
          label={t("settings.codexSessionCompression")}
          help={{
            title: t("settings.codexSessionCompression"),
            body: t("settings.codexSessionCompressionDescription"),
          }}
          description={
            sessionsBytes === null
              ? undefined
              : t("settings.codexSessionCompressionUsage", {
                  size: formatBytes(sessionsBytes),
                })
          }
          checked={sessionCompression}
          disabled={sessionCompressionSaving}
          onCheckedChange={(value) =>
            void handleSessionCompressionChange(value)
          }
        />
      )}

      <ConfirmDialog
        isOpen={showEnableConfirm}
        title={t("confirm.unifyCodexHistory.title")}
        message={t("confirm.unifyCodexHistory.message")}
        checkboxLabel={t("confirm.unifyCodexHistory.migrateExisting")}
        // 留在官方组的会话续聊时仍走官方，不跟着切换，默认勾上迁入
        checkboxDefaultChecked
        confirmText={t("confirm.unifyCodexHistory.confirm")}
        variant="info"
        onConfirm={handleEnableConfirm}
        onCancel={() => setShowEnableConfirm(false)}
      />

      <ConfirmDialog
        isOpen={showDisableConfirm}
        title={t("confirm.unifyCodexHistoryOff.title")}
        message={t("confirm.unifyCodexHistoryOff.message")}
        checkboxLabel={
          showRestoreOption
            ? t("confirm.unifyCodexHistoryOff.restoreBackup")
            : undefined
        }
        checkboxDefaultChecked
        confirmText={t("confirm.unifyCodexHistoryOff.confirm")}
        variant="info"
        onConfirm={(restoreBackup) => void handleDisableConfirm(restoreBackup)}
        onCancel={() => setShowDisableConfirm(false)}
      />
    </>
  );
}
