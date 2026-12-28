import { useCallback, useState } from "react";
import { useTranslation } from "react-i18next";
import { FormLabel } from "@/components/ui/form";
import { Download, Info, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { HelpTip } from "@/components/ui/help-tip";
import { toast } from "@/lib/toast";
import EndpointSpeedTest from "./EndpointSpeedTest";
import { ApiKeySection, EndpointField, ModelInputWithFetch } from "./shared";
import {
  canUseStoredRemoteProviderApiKey,
  fetchModelsForProviderConfig,
  getAgyModels,
  showFetchModelsError,
  type FetchedModel,
} from "@/lib/api/model-fetch";
import type { ManagementTarget } from "@/lib/api/remote";
import type { ProviderCategory } from "@/types";

interface EndpointCandidate {
  url: string;
}

interface GeminiFormFieldsProps {
  appId?: "gemini" | "agy";
  providerId?: string;
  modelFetchTarget?: ManagementTarget;
  // API Key
  shouldShowApiKey: boolean;
  apiKey: string;
  onApiKeyChange: (key: string) => void;
  apiKeyPlaceholder?: string;
  category?: ProviderCategory;
  shouldShowApiKeyLink: boolean;
  websiteUrl: string;
  isPartner?: boolean;
  partnerPromotionKey?: string;

  // Base URL
  shouldShowSpeedTest: boolean;
  endpointRequired?: boolean;
  endpointError?: string;
  apiKeyError?: string;
  baseUrl: string;
  onBaseUrlChange: (url: string) => void;
  isEndpointModalOpen: boolean;
  onEndpointModalToggle: (open: boolean) => void;
  onCustomEndpointsChange: (endpoints: string[]) => void;
  autoSelect: boolean;
  onAutoSelectChange: (checked: boolean) => void;

  // Model
  shouldShowModelField: boolean;
  model: string;
  onModelChange: (value: string) => void;

  // Speed Test Endpoints
  speedTestEndpoints: EndpointCandidate[];
}

export function GeminiFormFields({
  appId = "gemini",
  providerId,
  modelFetchTarget,
  shouldShowApiKey,
  apiKey,
  onApiKeyChange,
  apiKeyPlaceholder,
  category,
  shouldShowApiKeyLink,
  websiteUrl,
  isPartner,
  partnerPromotionKey,
  shouldShowSpeedTest,
  endpointRequired = appId !== "agy",
  endpointError,
  apiKeyError,
  baseUrl,
  onBaseUrlChange,
  isEndpointModalOpen,
  onEndpointModalToggle,
  onCustomEndpointsChange,
  autoSelect,
  onAutoSelectChange,
  shouldShowModelField,
  model,
  onModelChange,
  speedTestEndpoints,
}: GeminiFormFieldsProps) {
  const { t } = useTranslation();

  const [fetchedModels, setFetchedModels] = useState<FetchedModel[]>([]);
  const [isFetchingModels, setIsFetchingModels] = useState(false);

  const handleFetchModels = useCallback(() => {
    const agy = appId === "agy";
    const modelBaseUrl = baseUrl.trim();
    const hasApiKeyForFetch =
      !!apiKey ||
      canUseStoredRemoteProviderApiKey(modelFetchTarget, providerId);
    if (!agy && (!modelBaseUrl || !hasApiKeyForFetch)) {
      showFetchModelsError(null, t, {
        hasApiKey: hasApiKeyForFetch,
        hasBaseUrl: !!modelBaseUrl,
      });
      return;
    }
    setIsFetchingModels(true);
    (agy && modelFetchTarget?.type !== "remote"
      ? getAgyModels({ apiKey, baseUrl: modelBaseUrl })
      : fetchModelsForProviderConfig({
          app: appId,
          providerId,
          target: modelFetchTarget,
          baseUrl: modelBaseUrl,
          apiKey,
          // Gemini CLI discovers models via v1beta with x-goog-api-key.
          isFullUrl: false,
          apiFormat: "google-generative-ai",
        })
    )
      .then((models) => {
        setFetchedModels(models);
        if (models.length === 0) {
          toast.info(t("providerForm.fetchModelsEmpty"));
        } else {
          toast.success(
            t("providerForm.fetchModelsSuccess", { count: models.length }),
          );
        }
      })
      .catch((err) => {
        console.warn("[ModelFetch] Failed:", err);
        showFetchModelsError(err, t);
      })
      .finally(() => setIsFetchingModels(false));
  }, [appId, baseUrl, apiKey, modelFetchTarget, providerId, t]);

  // 检测是否为 Google 官方（使用 OAuth）
  const isGoogleOfficial =
    partnerPromotionKey?.toLowerCase() === "google-official";

  return (
    <>
      {/* Google OAuth 提示 */}
      {isGoogleOfficial && (
        <div className="rounded-lg border border-border-strong bg-subtle p-4">
          <div className="flex gap-3">
            <Info className="h-5 w-5 flex-shrink-0 text-fg-1" />
            <div className="space-y-1">
              <p className="text-sm font-medium text-fg-1">
                {t("provider.form.gemini.oauthTitle", {
                  defaultValue: "OAuth 认证模式",
                })}
              </p>
              <p className="text-sm text-fg-1">
                {/* Gemini CLI 已对个人账号停服；agy 的官方登录不受影响，仍用原说明 */}
                {appId === "gemini"
                  ? t("provider.form.gemini.oauthHintGeminiCli")
                  : t("provider.form.gemini.oauthHint", {
                      defaultValue:
                        "Google 官方使用 OAuth 个人认证，无需填写 API Key。首次使用时会自动打开浏览器进行登录。",
                    })}
              </p>
            </div>
          </div>
        </div>
      )}

      {/* API Key 输入框 */}
      {shouldShowApiKey && !isGoogleOfficial && (
        <ApiKeySection
          value={apiKey}
          error={apiKeyError}
          onChange={onApiKeyChange}
          category={category}
          required
          placeholder={
            apiKeyPlaceholder
              ? {
                  official: t("providerForm.officialNoApiKey", {
                    defaultValue: "官方供应商无需 API Key",
                  }),
                  thirdParty: apiKeyPlaceholder,
                }
              : undefined
          }
          shouldShowLink={shouldShowApiKeyLink}
          websiteUrl={websiteUrl}
          isPartner={isPartner}
          partnerPromotionKey={partnerPromotionKey}
        />
      )}

      {/* Base URL 输入框（统一使用与 Codex 相同的样式与交互） */}
      {shouldShowSpeedTest && (
        <EndpointField
          id="baseUrl"
          required={endpointRequired}
          error={endpointError}
          label={t("providerForm.apiEndpoint", { defaultValue: "API 端点" })}
          value={baseUrl}
          onChange={onBaseUrlChange}
          placeholder={t("providerForm.apiEndpointPlaceholder", {
            defaultValue: "https://your-api-endpoint.com/",
          })}
          help={
            appId === "agy" && !endpointRequired
              ? t("provider.form.agy.endpointHelp")
              : undefined
          }
          onManageClick={() => onEndpointModalToggle(true)}
          showManageButton={modelFetchTarget?.type !== "remote"}
        />
      )}

      {/* Model 输入框 */}
      {shouldShowModelField && (
        <div className="space-y-2">
          <div className="flex items-center justify-between">
            <div className="flex items-center gap-0.5">
              <FormLabel htmlFor="gemini-model">
                {t("provider.form.gemini.model", { defaultValue: "模型" })}
              </FormLabel>
              {appId === "agy" && (
                <HelpTip
                  title={t("provider.form.gemini.model", {
                    defaultValue: "模型",
                  })}
                >
                  {t("provider.form.agy.modelHelp")}
                </HelpTip>
              )}
            </div>
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={handleFetchModels}
              disabled={isFetchingModels}
              className="h-7 gap-1"
            >
              {isFetchingModels ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Download className="h-3.5 w-3.5" />
              )}
              {t("providerForm.fetchModels")}
            </Button>
          </div>
          <ModelInputWithFetch
            id="gemini-model"
            value={model}
            onChange={onModelChange}
            placeholder={
              appId === "agy" && !apiKey
                ? "Gemini 3.8 Flash (High)"
                : "gemini-3.6-flash"
            }
            fetchedModels={fetchedModels}
            isLoading={isFetchingModels}
          />
        </div>
      )}

      {/* 端点测速弹窗 */}
      {modelFetchTarget?.type !== "remote" &&
        shouldShowSpeedTest &&
        isEndpointModalOpen && (
          <EndpointSpeedTest
            appId={appId}
            providerId={providerId}
            value={baseUrl}
            onChange={onBaseUrlChange}
            initialEndpoints={speedTestEndpoints}
            visible={isEndpointModalOpen}
            onClose={() => onEndpointModalToggle(false)}
            autoSelect={autoSelect}
            onAutoSelectChange={onAutoSelectChange}
            onCustomEndpointsChange={onCustomEndpointsChange}
          />
        )}
    </>
  );
}
