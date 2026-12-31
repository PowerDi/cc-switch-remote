use crate::app_config::{InstalledSkill, UnmanagedSkill};
use crate::database::Profile;
use crate::prompt::Prompt;
use crate::provider::UniversalProvider;
use crate::services::omo::{OmoLocalFileData, OmoVariant, SLIM, STANDARD};
use crate::services::profile::{ProfilePayload, ProfileScope, ProfileService};
use crate::services::provider::EditorSave;
use crate::services::provider_secrets::{
    has_provider_toml_placeholder, is_model_fetch_header_placeholder,
    redact_inactive_provider_field, redact_provider_map_secret_values, redact_provider_toml,
    redact_secret_values, restore_provider_toml, restore_redacted_secret_values,
    restore_redacted_secret_values_for, uses_provider_toml, REDACTED_SECRET_SENTINEL,
};
use crate::services::skill::{
    DiscoverableSkill, ImportSkillSelection, SkillBackupEntry, SkillDiscoveryResult, SkillRepo,
    SkillService, SkillStorageLocation, SkillUninstallResult, SkillUpdateCheckResult,
};
use crate::services::OmoService;
use crate::services::ProviderSortUpdate;
use crate::{
    AppError, AppState, AppType, Database, McpServer, McpService, PromptService, Provider,
    ProviderService,
};
use indexmap::IndexMap;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
#[cfg(feature = "proxy-runtime")]
use std::fs;
#[cfg(feature = "proxy-runtime")]
use std::process::{Command, Stdio};
use std::str::FromStr;
use std::sync::Arc;
#[cfg(feature = "proxy-runtime")]
use std::time::Duration;

use crate::proxy::providers::codex_oauth_auth::{CodexOAuthError, CodexOAuthManager};
use crate::proxy::providers::copilot_auth::{
    CopilotAuthError, CopilotAuthManager, CopilotModel, GitHubAccount, GitHubDeviceCodeResponse,
};
use crate::proxy::providers::xai_oauth_auth::{XaiOAuthAccount, XaiOAuthError, XaiOAuthManager};

#[cfg(feature = "proxy-runtime")]
static ROUTING_RUNTIME: Lazy<Result<tokio::runtime::Runtime, String>> =
    Lazy::new(|| tokio::runtime::Runtime::new().map_err(|e| e.to_string()));
#[cfg(feature = "proxy-runtime")]
static ROUTING_STATE: Lazy<Result<AppState, String>> =
    Lazy::new(|| Ok(build_remote_app_state(open_routing_database()?)));

#[cfg(feature = "proxy-runtime")]
fn open_routing_database() -> Result<Arc<Database>, String> {
    let db = Database::init().map_err(|e| e.to_string())?;
    db.bypass_connection_local_caches();
    Ok(Arc::new(db))
}

static AUTH_RUNTIME: Lazy<Result<tokio::runtime::Runtime, String>> =
    Lazy::new(|| tokio::runtime::Runtime::new().map_err(|e| e.to_string()));
static COPILOT_AUTH_MANAGER: Lazy<Arc<CopilotAuthManager>> =
    Lazy::new(|| Arc::new(CopilotAuthManager::new(crate::config::get_app_config_dir())));
static CODEX_OAUTH_MANAGER: Lazy<Arc<CodexOAuthManager>> =
    Lazy::new(|| Arc::new(CodexOAuthManager::new(crate::config::get_app_config_dir())));
static XAI_OAUTH_MANAGER: Lazy<Arc<XaiOAuthManager>> =
    Lazy::new(|| Arc::new(XaiOAuthManager::new(crate::config::get_app_config_dir())));

fn build_remote_app_state(db: Arc<Database>) -> AppState {
    AppState::new_with_codex_oauth_manager_and_managed_auth_runtime(
        db,
        CODEX_OAUTH_MANAGER.clone(),
        crate::proxy::managed_auth_runtime::ManagedAuthRuntime {
            copilot: Some(COPILOT_AUTH_MANAGER.clone()),
            xai_oauth: Some(XAI_OAUTH_MANAGER.clone()),
        },
    )
}

const AUTH_PROVIDER_GITHUB_COPILOT: &str = "github_copilot";
const AUTH_PROVIDER_CODEX_OAUTH: &str = "codex_oauth";
const AUTH_PROVIDER_XAI_OAUTH: &str = "xai_oauth";

pub fn init_global_outbound_proxy_from_db() -> Result<(), String> {
    let db = Database::init().map_err(|e| e.to_string())?;
    let proxy_url = db.get_global_proxy_url().map_err(|e| e.to_string())?;

    if let Err(error) = crate::proxy::http_client::init(proxy_url.as_deref()) {
        if proxy_url.is_some() {
            let _ = db.set_global_proxy_url(None);
        }
        crate::proxy::http_client::init(None).map_err(|fallback_error| {
            format!(
                "Failed to initialize remote global outbound proxy: {error}; fallback direct initialization failed: {fallback_error}"
            )
        })?;
    }

    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StatusPayload {
    pub version: String,
    pub build: Option<String>,
    pub platform: String,
    pub arch: String,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileDto {
    pub id: String,
    pub name: String,
    pub payload: ProfilePayload,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
}

impl From<Profile> for ProfileDto {
    fn from(profile: Profile) -> Self {
        let payload = serde_json::from_str(&profile.payload).unwrap_or_else(|e| {
            log::warn!(
                "Failed to parse profile '{}' payload, using default: {e}",
                profile.id
            );
            ProfilePayload::default()
        });
        Self {
            id: profile.id,
            name: profile.name,
            payload,
            created_at: profile.created_at,
            updated_at: profile.updated_at,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentProfileIds {
    pub claude: Option<String>,
    pub claude_desktop: Option<String>,
    pub codex: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfilesResponse {
    pub profiles: Vec<ProfileDto>,
    pub current_ids: CurrentProfileIds,
}

#[derive(Debug, Clone, Serialize)]
pub struct ManagedAuthAccount {
    pub id: String,
    pub provider: String,
    pub login: String,
    pub avatar_url: Option<String>,
    pub authenticated_at: i64,
    pub is_default: bool,
    pub github_domain: String,
    pub requires_reauth: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ManagedAuthStatus {
    pub provider: String,
    pub authenticated: bool,
    pub default_account_id: Option<String>,
    pub migration_error: Option<String>,
    pub accounts: Vec<ManagedAuthAccount>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ManagedAuthDeviceCodeResponse {
    pub provider: String,
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

pub fn status_payload() -> StatusPayload {
    StatusPayload {
        version: env!("CARGO_PKG_VERSION").to_string(),
        build: option_env!("CC_SWITCH_REMOTE_HELPER_BUILD")
            .filter(|value| !value.trim().is_empty() && *value != "unknown")
            .map(str::to_string),
        platform: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        capabilities: crate::remote_capabilities::remote_helper_capabilities(),
    }
}

#[derive(Default, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFetchModelsOptions {
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub is_full_url: Option<bool>,
    pub models_url: Option<String>,
    pub custom_user_agent: Option<String>,
    pub api_format: Option<String>,
    pub request_headers: Option<std::collections::BTreeMap<String, String>>,
}

impl RemoteFetchModelsOptions {
    pub fn draft_api_key(&self) -> Option<&str> {
        self.api_key.as_deref().and_then(model_fetch_api_key)
    }

    pub fn has_model_fetch_header_placeholders(&self) -> bool {
        self.request_headers.as_ref().is_some_and(|headers| {
            headers
                .iter()
                .any(|(name, value)| is_model_fetch_header_placeholder(name, value))
        })
    }
}

fn model_fetch_api_key(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty() && value != REDACTED_SECRET_SENTINEL).then_some(value)
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTestUsageScriptOptions {
    pub script_code: String,
    pub timeout: Option<u64>,
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub access_token: Option<String>,
    pub user_id: Option<String>,
    pub template_type: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteBalanceOptions {
    pub base_url: String,
    pub api_key: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteCodingPlanQuotaOptions {
    pub base_url: String,
    pub api_key: String,
    pub access_key_id: Option<String>,
    pub secret_access_key: Option<String>,
    pub coding_plan_provider: Option<String>,
    pub team_organization_id: Option<String>,
    pub team_project_id: Option<String>,
}

fn auth_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    AUTH_RUNTIME.as_ref().map_err(Clone::clone)
}

pub fn fetch_models_for_provider(
    app_type: AppType,
    provider_id: &str,
    options_json: &str,
) -> Result<Vec<crate::services::model_fetch::FetchedModel>, String> {
    let options: RemoteFetchModelsOptions = serde_json::from_str(options_json)
        .map_err(|e| format!("Invalid model fetch options: {e}"))?;
    let provider = if provider_id.is_empty() {
        None
    } else {
        let db = Database::init().map_err(|e| e.to_string())?;
        Some(
            db.get_provider_by_id(provider_id, &app_type)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("Provider not found: {provider_id}"))?,
        )
    };
    auth_runtime()?.block_on(fetch_models_with_credentials(
        &app_type,
        provider.as_ref(),
        &options,
    ))
}

async fn fetch_models_with_credentials(
    app_type: &AppType,
    provider: Option<&Provider>,
    options: &RemoteFetchModelsOptions,
) -> Result<Vec<crate::services::model_fetch::FetchedModel>, String> {
    let (stored_base_url, stored_api_key) = provider
        .map(|provider| provider.resolve_usage_credentials(app_type))
        .unwrap_or_default();
    let base_url = options
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(stored_base_url.as_str());
    let api_key = if let Some(api_key) = options.draft_api_key() {
        match app_type {
            AppType::Pi => crate::pi_config::resolve_usage_api_key(api_key),
            AppType::Omp => crate::omp_config::resolve_usage_api_key(api_key),
            _ => api_key.to_string(),
        }
    } else {
        stored_api_key
    };
    let user_agent = crate::provider::parse_custom_user_agent(options.custom_user_agent.as_deref())
        .ok()
        .flatten();
    let request_headers = options.request_headers.as_ref().map(|headers| {
        let mut headers = headers.clone();
        if let Some(row) = provider {
            crate::services::provider_secrets::restore_model_fetch_headers(
                row,
                app_type,
                &mut headers,
            );
        }
        headers.retain(|name, value| !is_model_fetch_header_placeholder(name, value));
        headers
    });

    crate::services::model_fetch::fetch_models(
        base_url,
        model_fetch_api_key(&api_key).unwrap_or_default(),
        options.is_full_url.unwrap_or(false),
        options.models_url.as_deref(),
        user_agent,
        options.api_format.as_deref(),
        request_headers.as_ref(),
        false,
    )
    .await
}

fn build_command_state() -> Result<AppState, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    Ok(build_remote_app_state(db))
}

pub fn query_provider_usage(
    app_type: AppType,
    provider_id: &str,
) -> Result<crate::provider::UsageResult, String> {
    let state = build_command_state()?;
    auth_runtime()?
        .block_on(crate::services::ProviderService::query_usage(
            &state,
            app_type,
            provider_id,
        ))
        .map_err(|e| e.to_string())
}

pub fn test_usage_script(
    app_type: AppType,
    provider_id: &str,
    options_json: &str,
) -> Result<crate::provider::UsageResult, String> {
    let options: RemoteTestUsageScriptOptions = serde_json::from_str(options_json)
        .map_err(|e| format!("Invalid usage script test options: {e}"))?;
    let state = build_command_state()?;
    auth_runtime()?
        .block_on(crate::services::ProviderService::test_usage_script(
            &state,
            app_type,
            provider_id,
            &options.script_code,
            options.timeout.unwrap_or(10),
            options.api_key.as_deref(),
            options.base_url.as_deref(),
            options.access_token.as_deref(),
            options.user_id.as_deref(),
            options.template_type.as_deref(),
        ))
        .map_err(|e| e.to_string())
}

pub fn ensure_official_provider(app_type: AppType) -> Result<bool, String> {
    let provider_id = match app_type {
        AppType::ClaudeDesktop => crate::database::CLAUDE_DESKTOP_OFFICIAL_PROVIDER_ID,
        AppType::Codex => crate::database::CODEX_OFFICIAL_PROVIDER_ID,
        AppType::GrokBuild => crate::database::GROKBUILD_OFFICIAL_PROVIDER_ID,
        other => {
            return Err(format!(
                "Official seed restore is not supported for {}",
                other.as_str()
            ));
        }
    };
    let db = Database::init().map_err(|e| e.to_string())?;
    db.ensure_official_seed_by_id(provider_id, app_type)
        .map_err(|e| e.to_string())
}

pub fn get_balance(options_json: &str) -> Result<crate::provider::UsageResult, String> {
    let options: RemoteBalanceOptions =
        serde_json::from_str(options_json).map_err(|e| format!("Invalid balance options: {e}"))?;
    auth_runtime()?.block_on(crate::services::balance::get_balance(
        &options.base_url,
        &options.api_key,
    ))
}

pub fn get_coding_plan_quota(
    options_json: &str,
) -> Result<crate::services::subscription::SubscriptionQuota, String> {
    let options: RemoteCodingPlanQuotaOptions = serde_json::from_str(options_json)
        .map_err(|e| format!("Invalid coding plan quota options: {e}"))?;
    auth_runtime()?.block_on(crate::services::coding_plan::get_coding_plan_quota(
        &options.base_url,
        &options.api_key,
        options.access_key_id.as_deref(),
        options.secret_access_key.as_deref(),
        options.coding_plan_provider.as_deref(),
        options.team_organization_id.as_deref(),
        options.team_project_id.as_deref(),
    ))
}

pub fn fetch_codex_oauth_models(
    auth_provider: &str,
    account_id: Option<&str>,
) -> Result<Vec<crate::services::model_fetch::FetchedModel>, String> {
    if ensure_auth_provider(auth_provider)? != AUTH_PROVIDER_CODEX_OAUTH {
        return Err(format!(
            "Model list is only supported for {AUTH_PROVIDER_CODEX_OAUTH}"
        ));
    }

    auth_runtime()?.block_on(async {
        let resolved = match account_id
            .map(str::trim)
            .filter(|id| !id.is_empty() && *id != "-")
        {
            Some(id) => Some(id.to_string()),
            None => CODEX_OAUTH_MANAGER.default_account_id().await,
        };
        let Some(id) = resolved else {
            return Err("No ChatGPT account available".to_string());
        };

        let token = CODEX_OAUTH_MANAGER
            .get_valid_token_for_account(&id)
            .await
            .map_err(|e| format!("Codex OAuth token unavailable: {e}"))?;

        crate::services::codex_oauth_models::fetch_models_with_token(&token, &id).await
    })
}

#[derive(Debug, Deserialize)]
struct XaiModelsResponse {
    #[serde(default)]
    data: Vec<XaiModelEntry>,
}

#[derive(Debug, Deserialize)]
struct XaiModelEntry {
    id: String,
    #[serde(default)]
    owned_by: Option<String>,
}

pub fn fetch_xai_oauth_models(
    auth_provider: &str,
    account_id: Option<&str>,
) -> Result<Vec<crate::services::model_fetch::FetchedModel>, String> {
    if ensure_auth_provider(auth_provider)? != AUTH_PROVIDER_XAI_OAUTH {
        return Err(format!(
            "Model list is only supported for {AUTH_PROVIDER_XAI_OAUTH}"
        ));
    }

    auth_runtime()?.block_on(async {
        let resolved = match account_id
            .map(str::trim)
            .filter(|id| !id.is_empty() && *id != "-")
        {
            Some(id) => Some(id.to_string()),
            None => XAI_OAUTH_MANAGER.default_account_id().await,
        };
        let Some(id) = resolved else {
            return Err("No usable xAI account available".to_string());
        };

        let token = XAI_OAUTH_MANAGER
            .get_valid_token_for_account(&id)
            .await
            .map_err(|e| format!("xAI OAuth token unavailable: {e}"))?;

        let response = crate::proxy::http_client::get()
            .get(format!(
                "{}/models",
                crate::proxy::providers::XAI_API_BASE_URL
            ))
            .bearer_auth(token)
            .timeout(std::time::Duration::from_secs(15))
            .send()
            .await
            .map_err(|error| format!("xAI models request failed: {error}"))?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!("xAI models request failed: HTTP {status}"));
        }
        let payload: XaiModelsResponse = response
            .json()
            .await
            .map_err(|_| "xAI models response was not valid JSON".to_string())?;
        let mut models: Vec<crate::services::model_fetch::FetchedModel> = payload
            .data
            .into_iter()
            .map(|model| crate::services::model_fetch::FetchedModel {
                id: model.id,
                owned_by: model.owned_by,
            })
            .collect();
        models.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(models)
    })
}

pub fn get_codex_oauth_quota(
    auth_provider: &str,
    account_id: Option<&str>,
) -> Result<crate::services::subscription::SubscriptionQuota, String> {
    if ensure_auth_provider(auth_provider)? != AUTH_PROVIDER_CODEX_OAUTH {
        return Err(format!(
            "Quota is only supported for {AUTH_PROVIDER_CODEX_OAUTH}"
        ));
    }

    auth_runtime()?.block_on(async {
        let resolved = match account_id
            .map(str::trim)
            .filter(|id| !id.is_empty() && *id != "-")
        {
            Some(id) => Some(id.to_string()),
            None => CODEX_OAUTH_MANAGER.default_account_id().await,
        };
        let Some(id) = resolved else {
            return Ok(crate::services::subscription::SubscriptionQuota::not_found(
                AUTH_PROVIDER_CODEX_OAUTH,
            ));
        };

        let token = match CODEX_OAUTH_MANAGER.get_valid_token_for_account(&id).await {
            Ok(token) => token,
            Err(e) => {
                return Ok(crate::services::subscription::SubscriptionQuota::error(
                    AUTH_PROVIDER_CODEX_OAUTH,
                    crate::services::subscription::CredentialStatus::Expired,
                    format!("Codex OAuth token unavailable: {e}"),
                ));
            }
        };

        crate::services::subscription::query_codex_quota(
            &token,
            Some(&id),
            AUTH_PROVIDER_CODEX_OAUTH,
            "Codex OAuth access token expired or rejected. Please re-login via cc-switch.",
        )
        .await
    })
}

pub fn get_xai_oauth_quota(
    auth_provider: &str,
    account_id: Option<&str>,
) -> Result<crate::services::subscription::SubscriptionQuota, String> {
    if ensure_auth_provider(auth_provider)? != AUTH_PROVIDER_XAI_OAUTH {
        return Err(format!(
            "Quota is only supported for {AUTH_PROVIDER_XAI_OAUTH}"
        ));
    }

    auth_runtime()?.block_on(async {
        let resolved = match account_id
            .map(str::trim)
            .filter(|id| !id.is_empty() && *id != "-")
        {
            Some(id) => Some(id.to_string()),
            None => XAI_OAUTH_MANAGER.default_account_id().await,
        };
        let Some(id) = resolved else {
            return Ok(crate::services::subscription::SubscriptionQuota::not_found(
                AUTH_PROVIDER_XAI_OAUTH,
            ));
        };

        let token = match XAI_OAUTH_MANAGER.get_valid_token_for_account(&id).await {
            Ok(token) => token,
            Err(e) => {
                return Ok(crate::services::subscription::SubscriptionQuota::error(
                    AUTH_PROVIDER_XAI_OAUTH,
                    crate::services::subscription::CredentialStatus::Expired,
                    format!("xAI OAuth token unavailable: {e}"),
                ));
            }
        };

        crate::services::subscription_grok::query_grok_quota(
            &token,
            AUTH_PROVIDER_XAI_OAUTH,
            "Please re-login via cc-switch.",
        )
        .await
    })
}

pub fn get_subscription_quota(
    tool: &str,
) -> Result<crate::services::subscription::SubscriptionQuota, String> {
    auth_runtime()?.block_on(crate::services::subscription::get_subscription_quota(tool))
}

pub fn get_opencode_models() -> Result<Vec<crate::services::model_fetch::OpenCodeModelRef>, String>
{
    auth_runtime()?.block_on(crate::services::model_fetch::get_opencode_models())
}

pub fn fetch_copilot_models(
    auth_provider: &str,
    account_id: Option<&str>,
) -> Result<Vec<CopilotModel>, String> {
    if ensure_auth_provider(auth_provider)? != AUTH_PROVIDER_GITHUB_COPILOT {
        return Err(format!(
            "Model list is only supported for {AUTH_PROVIDER_GITHUB_COPILOT}"
        ));
    }

    auth_runtime()?.block_on(async {
        match account_id
            .map(str::trim)
            .filter(|id| !id.is_empty() && *id != "-")
        {
            Some(id) => COPILOT_AUTH_MANAGER
                .fetch_models_for_account(id)
                .await
                .map_err(|e| e.to_string()),
            None => COPILOT_AUTH_MANAGER
                .fetch_models()
                .await
                .map_err(|e| e.to_string()),
        }
    })
}

pub fn fetch_copilot_usage(
    auth_provider: &str,
    account_id: Option<&str>,
) -> Result<crate::proxy::providers::copilot_auth::CopilotUsageResponse, String> {
    if ensure_auth_provider(auth_provider)? != AUTH_PROVIDER_GITHUB_COPILOT {
        return Err(format!(
            "Usage is only supported for {AUTH_PROVIDER_GITHUB_COPILOT}"
        ));
    }

    auth_runtime()?.block_on(async {
        match account_id
            .map(str::trim)
            .filter(|id| !id.is_empty() && *id != "-")
        {
            Some(id) => COPILOT_AUTH_MANAGER
                .fetch_usage_for_account(id)
                .await
                .map_err(|e| e.to_string()),
            None => COPILOT_AUTH_MANAGER
                .fetch_usage()
                .await
                .map_err(|e| e.to_string()),
        }
    })
}

fn ensure_auth_provider(auth_provider: &str) -> Result<&'static str, String> {
    match auth_provider {
        AUTH_PROVIDER_GITHUB_COPILOT => Ok(AUTH_PROVIDER_GITHUB_COPILOT),
        AUTH_PROVIDER_CODEX_OAUTH => Ok(AUTH_PROVIDER_CODEX_OAUTH),
        AUTH_PROVIDER_XAI_OAUTH => Ok(AUTH_PROVIDER_XAI_OAUTH),
        _ => Err(format!("Unsupported auth provider: {auth_provider}")),
    }
}

fn map_auth_account(
    provider: &str,
    account: GitHubAccount,
    default_account_id: Option<&str>,
) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: default_account_id == Some(account.id.as_str()),
        id: account.id,
        provider: provider.to_string(),
        login: account.login,
        avatar_url: account.avatar_url,
        authenticated_at: account.authenticated_at,
        github_domain: account.github_domain,
        requires_reauth: false,
    }
}

fn map_xai_auth_account(
    provider: &str,
    account: XaiOAuthAccount,
    default_account_id: Option<&str>,
) -> ManagedAuthAccount {
    ManagedAuthAccount {
        is_default: default_account_id == Some(account.id.as_str()),
        id: account.id,
        provider: provider.to_string(),
        login: account.login,
        avatar_url: account.avatar_url,
        authenticated_at: account.authenticated_at,
        github_domain: "github.com".to_string(),
        requires_reauth: account.requires_reauth,
    }
}

fn map_device_code_response(
    provider: &str,
    response: GitHubDeviceCodeResponse,
) -> ManagedAuthDeviceCodeResponse {
    ManagedAuthDeviceCodeResponse {
        provider: provider.to_string(),
        device_code: response.device_code,
        user_code: response.user_code,
        verification_uri: response.verification_uri,
        expires_in: response.expires_in,
        interval: response.interval,
    }
}

pub fn auth_start_login(
    auth_provider: &str,
    github_domain: Option<&str>,
    target_account_id: Option<&str>,
) -> Result<ManagedAuthDeviceCodeResponse, String> {
    let auth_provider = ensure_auth_provider(auth_provider)?;
    auth_runtime()?.block_on(async {
        match auth_provider {
            AUTH_PROVIDER_GITHUB_COPILOT => {
                if target_account_id.is_some() {
                    return Err(
                        "Targeted re-authentication is only supported for Codex OAuth".to_string(),
                    );
                }
                let response = COPILOT_AUTH_MANAGER
                    .start_device_flow(github_domain)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(map_device_code_response(auth_provider, response))
            }
            AUTH_PROVIDER_CODEX_OAUTH => {
                let response = CODEX_OAUTH_MANAGER
                    .start_device_flow(target_account_id)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(map_device_code_response(auth_provider, response))
            }
            AUTH_PROVIDER_XAI_OAUTH => {
                if target_account_id.is_some() {
                    return Err(
                        "Targeted re-authentication is only supported for Codex OAuth".to_string(),
                    );
                }
                let response = XAI_OAUTH_MANAGER
                    .start_device_flow()
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(map_device_code_response(auth_provider, response))
            }
            _ => unreachable!(),
        }
    })
}

pub fn auth_poll_for_account(
    auth_provider: &str,
    device_code: &str,
    github_domain: Option<&str>,
) -> Result<Option<ManagedAuthAccount>, String> {
    let auth_provider = ensure_auth_provider(auth_provider)?;
    auth_runtime()?.block_on(async {
        match auth_provider {
            AUTH_PROVIDER_GITHUB_COPILOT => {
                match COPILOT_AUTH_MANAGER
                    .poll_for_token(device_code, github_domain)
                    .await
                {
                    Ok(account) => {
                        let default_account_id =
                            COPILOT_AUTH_MANAGER.get_status().await.default_account_id;
                        Ok(account.map(|account| {
                            map_auth_account(auth_provider, account, default_account_id.as_deref())
                        }))
                    }
                    Err(CopilotAuthError::AuthorizationPending) => Ok(None),
                    Err(e) => Err(e.to_string()),
                }
            }
            AUTH_PROVIDER_CODEX_OAUTH => {
                // The long-lived helper dispatcher executes JSON commands serially, so
                // the command boundary already excludes concurrent provider mutations.
                match CODEX_OAUTH_MANAGER
                    .poll_for_token(device_code, || async {})
                    .await
                {
                    Ok(account) => {
                        let default_account_id =
                            CODEX_OAUTH_MANAGER.get_status().await.default_account_id;
                        Ok(account.map(|account| {
                            map_auth_account(auth_provider, account, default_account_id.as_deref())
                        }))
                    }
                    Err(CodexOAuthError::AuthorizationPending) => Ok(None),
                    Err(e) => Err(e.to_string()),
                }
            }
            AUTH_PROVIDER_XAI_OAUTH => match XAI_OAUTH_MANAGER.poll_for_token(device_code).await {
                Ok(account) => {
                    let default_account_id =
                        XAI_OAUTH_MANAGER.get_status().await.default_account_id;
                    Ok(account.map(|account| {
                        map_xai_auth_account(auth_provider, account, default_account_id.as_deref())
                    }))
                }
                Err(XaiOAuthError::AuthorizationPending) => Ok(None),
                Err(e) => Err(e.to_string()),
            },
            _ => unreachable!(),
        }
    })
}

pub fn auth_cancel_login(auth_provider: &str, device_code: &str) -> Result<bool, String> {
    let auth_provider = ensure_auth_provider(auth_provider)?;
    if auth_provider != AUTH_PROVIDER_CODEX_OAUTH {
        return Err("Login cancellation is only supported for Codex OAuth".to_string());
    }

    Ok(auth_runtime()?.block_on(CODEX_OAUTH_MANAGER.cancel_device_flow(device_code)))
}

pub fn auth_list_accounts(auth_provider: &str) -> Result<Vec<ManagedAuthAccount>, String> {
    let auth_provider = ensure_auth_provider(auth_provider)?;
    auth_runtime()?.block_on(async {
        match auth_provider {
            AUTH_PROVIDER_GITHUB_COPILOT => {
                let status = COPILOT_AUTH_MANAGER.get_status().await;
                let default_account_id = status.default_account_id.clone();
                Ok(status
                    .accounts
                    .into_iter()
                    .map(|account| {
                        map_auth_account(auth_provider, account, default_account_id.as_deref())
                    })
                    .collect())
            }
            AUTH_PROVIDER_CODEX_OAUTH => {
                let status = CODEX_OAUTH_MANAGER.get_status().await;
                let default_account_id = status.default_account_id.clone();
                Ok(status
                    .accounts
                    .into_iter()
                    .map(|account| {
                        map_auth_account(auth_provider, account, default_account_id.as_deref())
                    })
                    .collect())
            }
            AUTH_PROVIDER_XAI_OAUTH => {
                let status = XAI_OAUTH_MANAGER.get_status().await;
                let default_account_id = status.default_account_id.clone();
                Ok(status
                    .accounts
                    .into_iter()
                    .map(|account| {
                        map_xai_auth_account(auth_provider, account, default_account_id.as_deref())
                    })
                    .collect())
            }
            _ => unreachable!(),
        }
    })
}

pub fn auth_get_status(auth_provider: &str) -> Result<ManagedAuthStatus, String> {
    let auth_provider = ensure_auth_provider(auth_provider)?;
    auth_runtime()?.block_on(async {
        match auth_provider {
            AUTH_PROVIDER_GITHUB_COPILOT => {
                let status = COPILOT_AUTH_MANAGER.get_status().await;
                let default_account_id = status.default_account_id.clone();
                Ok(ManagedAuthStatus {
                    provider: auth_provider.to_string(),
                    authenticated: status.authenticated,
                    default_account_id: default_account_id.clone(),
                    migration_error: status.migration_error,
                    accounts: status
                        .accounts
                        .into_iter()
                        .map(|account| {
                            map_auth_account(auth_provider, account, default_account_id.as_deref())
                        })
                        .collect(),
                })
            }
            AUTH_PROVIDER_CODEX_OAUTH => {
                let status = CODEX_OAUTH_MANAGER.get_status().await;
                let default_account_id = status.default_account_id.clone();
                Ok(ManagedAuthStatus {
                    provider: auth_provider.to_string(),
                    authenticated: status.authenticated,
                    default_account_id: default_account_id.clone(),
                    migration_error: None,
                    accounts: status
                        .accounts
                        .into_iter()
                        .map(|account| {
                            map_auth_account(auth_provider, account, default_account_id.as_deref())
                        })
                        .collect(),
                })
            }
            AUTH_PROVIDER_XAI_OAUTH => {
                let status = XAI_OAUTH_MANAGER.get_status().await;
                let default_account_id = status.default_account_id.clone();
                Ok(ManagedAuthStatus {
                    provider: auth_provider.to_string(),
                    authenticated: status.authenticated,
                    default_account_id: default_account_id.clone(),
                    migration_error: None,
                    accounts: status
                        .accounts
                        .into_iter()
                        .map(|account| {
                            map_xai_auth_account(
                                auth_provider,
                                account,
                                default_account_id.as_deref(),
                            )
                        })
                        .collect(),
                })
            }
            _ => unreachable!(),
        }
    })
}

pub fn auth_remove_account(auth_provider: &str, account_id: &str) -> Result<bool, String> {
    let auth_provider = ensure_auth_provider(auth_provider)?;
    auth_runtime()?.block_on(async {
        match auth_provider {
            AUTH_PROVIDER_GITHUB_COPILOT => COPILOT_AUTH_MANAGER
                .remove_account(account_id)
                .await
                .map_err(|e| e.to_string())?,
            AUTH_PROVIDER_CODEX_OAUTH => CODEX_OAUTH_MANAGER
                .remove_account(account_id)
                .await
                .map_err(|e| e.to_string())?,
            AUTH_PROVIDER_XAI_OAUTH => XAI_OAUTH_MANAGER
                .remove_account(account_id)
                .await
                .map_err(|e| e.to_string())?,
            _ => unreachable!(),
        }
        Ok(true)
    })
}

pub fn auth_set_default_account(auth_provider: &str, account_id: &str) -> Result<bool, String> {
    let auth_provider = ensure_auth_provider(auth_provider)?;
    auth_runtime()?.block_on(async {
        match auth_provider {
            AUTH_PROVIDER_GITHUB_COPILOT => COPILOT_AUTH_MANAGER
                .set_default_account(account_id)
                .await
                .map_err(|e| e.to_string())?,
            AUTH_PROVIDER_CODEX_OAUTH => CODEX_OAUTH_MANAGER
                .set_default_account(account_id)
                .await
                .map_err(|e| e.to_string())?,
            AUTH_PROVIDER_XAI_OAUTH => XAI_OAUTH_MANAGER
                .set_default_account(account_id)
                .await
                .map_err(|e| e.to_string())?,
            _ => unreachable!(),
        }
        Ok(true)
    })
}

pub fn auth_logout(auth_provider: &str) -> Result<bool, String> {
    let auth_provider = ensure_auth_provider(auth_provider)?;
    auth_runtime()?.block_on(async {
        match auth_provider {
            AUTH_PROVIDER_GITHUB_COPILOT => COPILOT_AUTH_MANAGER
                .clear_auth()
                .await
                .map_err(|e| e.to_string())?,
            AUTH_PROVIDER_CODEX_OAUTH => CODEX_OAUTH_MANAGER
                .clear_auth()
                .await
                .map_err(|e| e.to_string())?,
            AUTH_PROVIDER_XAI_OAUTH => XAI_OAUTH_MANAGER
                .clear_auth()
                .await
                .map_err(|e| e.to_string())?,
            _ => unreachable!(),
        }
        Ok(true)
    })
}

#[cfg(feature = "proxy-runtime")]
fn routing_runtime() -> Result<&'static tokio::runtime::Runtime, String> {
    ROUTING_RUNTIME.as_ref().map_err(Clone::clone)
}

#[cfg(feature = "proxy-runtime")]
fn routing_state() -> Result<&'static AppState, String> {
    ROUTING_STATE.as_ref().map_err(Clone::clone)
}

/// Inspect only the proxy owned by this helper, without initializing a database
/// or probing the host's independently running daemon.
pub(super) fn session_routing_running() -> bool {
    #[cfg(feature = "proxy-runtime")]
    if let Some(Ok(state)) = Lazy::get(&ROUTING_STATE) {
        return state.proxy_service.running_now().unwrap_or(true);
    }
    false
}

#[cfg(feature = "proxy-runtime")]
const ROUTING_DAEMON_SERVICE_NAME: &str = "cc-switch-remote-routing.service";
#[cfg(feature = "proxy-runtime")]
const ROUTING_DAEMON_PID_FILE: &str = "routing-runtime.pid";
#[cfg(feature = "proxy-runtime")]
const ROUTING_DAEMON_LOG_FILE: &str = "routing-runtime.log";

#[cfg(feature = "proxy-runtime")]
fn routing_daemon_runtime_dir() -> std::path::PathBuf {
    crate::config::get_app_config_dir().join("runtime")
}

#[cfg(feature = "proxy-runtime")]
fn routing_daemon_pid_path() -> std::path::PathBuf {
    routing_daemon_runtime_dir().join(ROUTING_DAEMON_PID_FILE)
}

#[cfg(feature = "proxy-runtime")]
fn routing_daemon_log_path() -> std::path::PathBuf {
    routing_daemon_runtime_dir().join(ROUTING_DAEMON_LOG_FILE)
}

#[cfg(feature = "proxy-runtime")]
fn quote_systemd_exec_arg(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(feature = "proxy-runtime")]
fn routing_daemon_service_unit(helper_path: &str) -> String {
    format!(
        r#"[Unit]
Description=CC Switch Remote Routing Runtime
After=network-online.target

[Service]
Type=simple
ExecStart={} --json routing-runtime daemon-run
Restart=on-failure
RestartSec=3

[Install]
WantedBy=default.target
"#,
        quote_systemd_exec_arg(helper_path)
    )
}

#[cfg(feature = "proxy-runtime")]
fn routing_status_probe_url(listen_address: &str, listen_port: u16) -> String {
    let host = match listen_address {
        "0.0.0.0" => "127.0.0.1".to_string(),
        "::" => "[::1]".to_string(),
        value if value.contains(':') && !value.starts_with('[') => format!("[{value}]"),
        value => value.to_string(),
    };
    format!("http://{host}:{listen_port}/status")
}

#[cfg(feature = "proxy-runtime")]
fn proxy_info_from_status(
    status: &crate::proxy::types::ProxyStatus,
) -> crate::proxy::types::ProxyServerInfo {
    crate::proxy::types::ProxyServerInfo {
        address: status.address.clone(),
        port: status.port,
        started_at: chrono::Utc::now().to_rfc3339(),
    }
}

#[cfg(feature = "proxy-runtime")]
async fn probe_routing_runtime_status(
    state: &AppState,
) -> Result<crate::proxy::types::ProxyStatus, String> {
    let config = state
        .db
        .get_listen_config()
        .await
        .map_err(|e| format!("获取代理配置失败: {e}"))?;

    if config.listen_port == 0 {
        return Ok(crate::proxy::types::ProxyStatus {
            running: false,
            address: config.listen_address,
            port: config.listen_port,
            ..Default::default()
        });
    }

    let url = routing_status_probe_url(&config.listen_address, config.listen_port);
    match reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|e| e.to_string())?
        .get(url)
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => response
            .json::<crate::proxy::types::ProxyStatus>()
            .await
            .map_err(|e| format!("解析远程路由状态失败: {e}")),
        _ => Ok(crate::proxy::types::ProxyStatus {
            running: false,
            address: config.listen_address,
            port: config.listen_port,
            ..Default::default()
        }),
    }
}

#[cfg(feature = "proxy-runtime")]
async fn effective_routing_runtime_status(
    state: &AppState,
) -> Result<crate::proxy::types::ProxyStatus, String> {
    let in_process = state.proxy_service.get_status().await?;
    if in_process.running {
        return Ok(in_process);
    }
    probe_routing_runtime_status(state).await
}

#[cfg(feature = "proxy-runtime")]
fn systemd_user_service_path() -> std::path::PathBuf {
    crate::config::get_home_dir()
        .join(".config")
        .join("systemd")
        .join("user")
        .join(ROUTING_DAEMON_SERVICE_NAME)
}

#[cfg(feature = "proxy-runtime")]
fn run_systemctl_user(args: &[&str]) -> Result<(), String> {
    let output = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .map_err(|e| format!("systemctl --user 执行失败: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Err(if stderr.is_empty() { stdout } else { stderr })
}

#[cfg(feature = "proxy-runtime")]
fn start_systemd_user_daemon() -> Result<(), String> {
    let helper_path = std::env::current_exe()
        .map_err(|e| format!("获取 Helper 路径失败: {e}"))?
        .to_string_lossy()
        .to_string();
    let service_path = systemd_user_service_path();
    let service_dir = service_path
        .parent()
        .ok_or_else(|| "无法解析 systemd user service 目录".to_string())?;
    fs::create_dir_all(service_dir).map_err(|e| format!("创建 systemd user 目录失败: {e}"))?;
    fs::write(&service_path, routing_daemon_service_unit(&helper_path))
        .map_err(|e| format!("写入 systemd user service 失败: {e}"))?;

    run_systemctl_user(&["daemon-reload"])?;
    run_systemctl_user(&["enable", "--now", ROUTING_DAEMON_SERVICE_NAME])
}

#[cfg(feature = "proxy-runtime")]
fn spawn_detached_routing_daemon() -> Result<(), String> {
    fs::create_dir_all(routing_daemon_runtime_dir())
        .map_err(|e| format!("创建远程路由运行目录失败: {e}"))?;
    let helper_path = std::env::current_exe().map_err(|e| format!("获取 Helper 路径失败: {e}"))?;
    let log_file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(routing_daemon_log_path())
        .map_err(|e| format!("打开远程路由日志失败: {e}"))?;
    let log_file_for_stderr = log_file
        .try_clone()
        .map_err(|e| format!("复制远程路由日志句柄失败: {e}"))?;

    let mut command = Command::new("setsid");
    command
        .arg(&helper_path)
        .args(["--json", "routing-runtime", "daemon-run"])
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_file_for_stderr));

    let child = match command.spawn() {
        Ok(child) => child,
        Err(_) => {
            let log_file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(routing_daemon_log_path())
                .map_err(|e| format!("打开远程路由日志失败: {e}"))?;
            let log_file_for_stderr = log_file
                .try_clone()
                .map_err(|e| format!("复制远程路由日志句柄失败: {e}"))?;
            Command::new(helper_path)
                .args(["--json", "routing-runtime", "daemon-run"])
                .stdin(Stdio::null())
                .stdout(Stdio::from(log_file))
                .stderr(Stdio::from(log_file_for_stderr))
                .spawn()
                .map_err(|e| format!("启动远程路由后台进程失败: {e}"))?
        }
    };

    fs::write(routing_daemon_pid_path(), child.id().to_string())
        .map_err(|e| format!("写入远程路由 PID 失败: {e}"))?;
    Ok(())
}

#[cfg(feature = "proxy-runtime")]
fn stop_pid_file_daemon() -> Result<bool, String> {
    let pid_path = routing_daemon_pid_path();
    let raw = match fs::read_to_string(&pid_path) {
        Ok(value) => value,
        Err(_) => return Ok(false),
    };
    let pid = raw
        .trim()
        .parse::<u32>()
        .map_err(|e| format!("远程路由 PID 无效: {e}"))?;
    let status = Command::new("kill")
        .arg(pid.to_string())
        .status()
        .map_err(|e| format!("停止远程路由后台进程失败: {e}"))?;
    let _ = fs::remove_file(pid_path);
    Ok(status.success())
}

#[cfg(feature = "proxy-runtime")]
async fn wait_for_routing_status(
    state: &AppState,
    running: bool,
) -> Result<crate::proxy::types::ProxyStatus, String> {
    let mut last = effective_routing_runtime_status(state).await?;
    for _ in 0..20 {
        if last.running == running {
            return Ok(last);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        last = effective_routing_runtime_status(state).await?;
    }
    Ok(last)
}

#[cfg(feature = "proxy-runtime")]
const REMOTE_ROUTING_APP_TYPES: [&str; 4] = ["claude", "codex", "gemini", "grokbuild"];

#[cfg(feature = "proxy-runtime")]
async fn repair_enabled_routing_takeovers(state: &AppState) -> Result<(), String> {
    let status = effective_routing_runtime_status(state).await?;
    let external = status.running && !state.proxy_service.is_running().await;
    for app_type in REMOTE_ROUTING_APP_TYPES {
        let config = state
            .db
            .get_proxy_config_for_app(&AppType::from_str(app_type).map_err(|e| e.to_string())?)
            .await
            .map_err(|e| e.to_string())?;
        let app = AppType::from_str(app_type).map_err(|e| e.to_string())?;
        if config.enabled || crate::mode::current::is_proxy(&app) {
            crate::mode::controller::enter_with_route_in_runtime(state, &app, None, None, external)
                .await?;
        }
    }
    Ok(())
}

#[cfg(feature = "proxy-runtime")]
async fn disable_enabled_routing_takeovers(state: &AppState) -> Result<(), String> {
    for app_type in REMOTE_ROUTING_APP_TYPES {
        let app = app_mode_app(app_type)?;
        crate::mode::controller::exit(state, &app).await?;
    }
    Ok(())
}

#[cfg(feature = "proxy-runtime")]
pub fn routing_runtime_status() -> Result<crate::proxy::types::ProxyStatus, String> {
    let state = routing_state()?;
    routing_runtime()?.block_on(effective_routing_runtime_status(state))
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn routing_runtime_status() -> Result<crate::proxy::types::ProxyStatus, String> {
    Err("This helper build does not include remote routing runtime support".to_string())
}

#[cfg(feature = "proxy-runtime")]
pub fn routing_runtime_start() -> Result<crate::proxy::types::ProxyServerInfo, String> {
    let state = routing_state()?;
    routing_runtime()?.block_on(async {
        let info = state.proxy_service.start().await?;
        repair_enabled_routing_takeovers(state).await?;
        Ok(info)
    })
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn routing_runtime_start() -> Result<crate::proxy::types::ProxyServerInfo, String> {
    Err("This helper build does not include remote routing runtime support".to_string())
}

// ========== app-mode：应用页模式行（直连 / 路由 / 聚合）==========
//
// 远端 helper 与桌面端共用同一套模式逻辑（mode::controller），这里只是薄适配器：
// 没有 proxy-runtime 的 helper 构建明确报「不支持」，不静默降级、不写配置。

#[cfg(feature = "proxy-runtime")]
fn app_mode_app(app_type: &str) -> Result<AppType, String> {
    let app = AppType::from_str(app_type).map_err(|_| format!("Invalid app type: {app_type}"))?;
    if !app.spec().local_proxy {
        return Err(format!("{} 不支持路由模式", app.as_str()));
    }
    Ok(app)
}

#[cfg(feature = "proxy-runtime")]
pub fn app_mode_view(app_type: &str) -> Result<crate::mode::controller::AppModeView, String> {
    let state = routing_state()?;
    crate::mode::controller::app_mode_view(state, &app_mode_app(app_type)?)
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn app_mode_view(_app_type: &str) -> Result<crate::mode::controller::AppModeView, String> {
    Err("This helper build does not include remote app mode support".to_string())
}

#[cfg(feature = "proxy-runtime")]
pub fn app_mode_enter(app_type: &str, stack: bool, route: Option<&str>) -> Result<(), String> {
    let state = routing_state()?;
    let app = app_mode_app(app_type)?;
    routing_runtime()?.block_on(async move {
        crate::mode::controller::enter_with_route(state, &app, stack, route).await
    })
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn app_mode_enter(_app_type: &str, _stack: bool, _route: Option<&str>) -> Result<(), String> {
    Err("This helper build does not include remote app mode support".to_string())
}

#[cfg(feature = "proxy-runtime")]
pub fn app_mode_exit(app_type: &str) -> Result<(), String> {
    let state = routing_state()?;
    let app = app_mode_app(app_type)?;
    routing_runtime()?.block_on(async move { crate::mode::controller::exit(state, &app).await })
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn app_mode_exit(_app_type: &str) -> Result<(), String> {
    Err("This helper build does not include remote app mode support".to_string())
}

#[cfg(feature = "proxy-runtime")]
pub fn app_mode_set_route(
    app_type: &str,
    provider_id: &str,
) -> Result<crate::mode::controller::RouteSwitchResult, String> {
    let state = routing_state()?;
    let app = app_mode_app(app_type)?;
    routing_runtime()?
        .block_on(async move { crate::mode::controller::set_route(state, &app, provider_id).await })
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn app_mode_set_route(
    _app_type: &str,
    _provider_id: &str,
) -> Result<crate::mode::controller::RouteSwitchResult, String> {
    Err("This helper build does not include remote app mode support".to_string())
}

#[cfg(feature = "proxy-runtime")]
pub fn app_mode_direct_provider(app_type: &str) -> Result<Option<String>, String> {
    let state = routing_state()?;
    crate::mode::controller::direct_provider_id(state, &app_mode_app(app_type)?)
        .map_err(|error| error.to_string())
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn app_mode_direct_provider(_app_type: &str) -> Result<Option<String>, String> {
    Err("This helper build does not include remote app mode support".to_string())
}

#[cfg(feature = "proxy-runtime")]
pub fn app_mode_takeover_status() -> Result<crate::proxy::types::ProxyTakeoverStatus, String> {
    let state = routing_state()?;
    routing_runtime()?.block_on(state.proxy_service.get_takeover_status())
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn app_mode_takeover_status() -> Result<crate::proxy::types::ProxyTakeoverStatus, String> {
    Err("This helper build does not include remote app mode support".to_string())
}

#[cfg(feature = "proxy-runtime")]
pub fn app_mode_exit_apps_in_mode(stack: bool) -> Result<Vec<String>, String> {
    let state = routing_state()?;
    routing_runtime()?.block_on(crate::mode::controller::exit_apps_in_mode(state, stack))
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn app_mode_exit_apps_in_mode(_stack: bool) -> Result<Vec<String>, String> {
    Err("This helper build does not include remote app mode support".to_string())
}

#[cfg(feature = "proxy-runtime")]
pub fn app_mode_stack(app_type: &str) -> Result<crate::mode::stack::StackView, String> {
    let state = routing_state()?;
    let app = app_mode_app(app_type)?;
    routing_runtime()?.block_on(crate::mode::controller::stack_view_with_clients(
        state, &app,
    ))
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn app_mode_stack(_app_type: &str) -> Result<crate::mode::stack::StackView, String> {
    Err("This helper build does not include remote app mode support".to_string())
}

/// Stack 名单写入结果：`notice` 是写入成功后的提示；`error` 非空表示写入失败，
/// `partial` 为真说明已经部分写入（下次操作或重启时会补完）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppModeStackWriteResult {
    pub notice: Option<String>,
    pub error: Option<String>,
    pub partial: bool,
}

/// 把一家加入或移出 Stack 名单。写入失败不当作命令失败返回：`partial` 对调用方有意义，
/// 用结构化 data 回传（同样的信息走 error 字符串会丢）。
#[cfg(feature = "proxy-runtime")]
pub fn app_mode_set_stack_member(
    app_type: &str,
    provider_id: &str,
    enabled: bool,
) -> Result<AppModeStackWriteResult, String> {
    let state = routing_state()?;
    let app = app_mode_app(app_type)?;
    match routing_runtime()?.block_on(crate::mode::controller::set_stack_member(
        state,
        &app,
        provider_id,
        enabled,
    )) {
        Ok(notice) => Ok(AppModeStackWriteResult {
            notice: notice.map(str::to_string),
            error: None,
            partial: false,
        }),
        Err(error) => Ok(AppModeStackWriteResult {
            notice: None,
            error: Some(error.message),
            partial: error.partial,
        }),
    }
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn app_mode_set_stack_member(
    _app_type: &str,
    _provider_id: &str,
    _enabled: bool,
) -> Result<AppModeStackWriteResult, String> {
    Err("This helper build does not include remote app mode support".to_string())
}

#[cfg(feature = "proxy-runtime")]
pub fn app_mode_adopt_codex_catalog() -> Result<Option<&'static str>, String> {
    let state = routing_state()?;
    routing_runtime()?.block_on(crate::mode::controller::adopt_codex_stack_catalog(state))
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn app_mode_adopt_codex_catalog() -> Result<Option<&'static str>, String> {
    Err("This helper build does not include remote app mode support".to_string())
}

#[cfg(feature = "proxy-runtime")]
pub fn app_mode_restart_codex_daemon(
) -> Result<crate::services::provider::codex_client_catalog::RestartOutcome, String> {
    // off_runtime 返回 Result<Result<RestartOutcome, String>, AppError>：外层是后台线程，
    // 内层是重启本身的结果。
    routing_runtime()?
        .block_on(async {
            crate::services::provider::codex_direct::off_runtime(
                crate::services::provider::codex_client_catalog::restart_daemon,
            )
            .await
        })
        .map_err(|error| error.to_string())?
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn app_mode_restart_codex_daemon(
) -> Result<crate::services::provider::codex_client_catalog::RestartOutcome, String> {
    Err("This helper build does not include remote app mode support".to_string())
}

#[cfg(feature = "proxy-runtime")]
pub fn routing_runtime_stop() -> Result<bool, String> {
    let state = routing_state()?;
    routing_runtime()?.block_on(async {
        disable_enabled_routing_takeovers(state).await?;
        if state.proxy_service.is_running().await {
            state.proxy_service.stop().await?;
        }
        Ok(true)
    })
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn routing_runtime_stop() -> Result<bool, String> {
    Err("This helper build does not include remote routing runtime support".to_string())
}

#[cfg(feature = "proxy-runtime")]
pub fn routing_runtime_daemon_status() -> Result<crate::proxy::types::ProxyStatus, String> {
    routing_runtime_status()
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn routing_runtime_daemon_status() -> Result<crate::proxy::types::ProxyStatus, String> {
    Err("This helper build does not include remote routing daemon support".to_string())
}

#[cfg(feature = "proxy-runtime")]
pub fn routing_runtime_daemon_start() -> Result<crate::proxy::types::ProxyServerInfo, String> {
    let state = routing_state()?;
    routing_runtime()?.block_on(async {
        let current = effective_routing_runtime_status(state).await?;
        if current.running {
            repair_enabled_routing_takeovers(state).await?;
            return Ok(proxy_info_from_status(&current));
        }

        let systemd_error = match start_systemd_user_daemon() {
            Ok(()) => {
                let status = wait_for_routing_status(state, true).await?;
                if status.running {
                    repair_enabled_routing_takeovers(state).await?;
                    return Ok(proxy_info_from_status(&status));
                }
                let error = "systemd user service 启动后未就绪".to_string();
                log::warn!("{error}，回退后台进程");
                let _ = run_systemctl_user(&["disable", "--now", ROUTING_DAEMON_SERVICE_NAME]);
                Some(error)
            }
            Err(error) => {
                log::warn!("远程路由 systemd user 启动失败，回退后台进程: {error}");
                Some(error)
            }
        };

        spawn_detached_routing_daemon()?;
        let status = wait_for_routing_status(state, true).await?;
        if !status.running {
            return Err(format!(
                "远程路由 daemon 启动后未就绪，systemd 状态: {}",
                systemd_error.unwrap_or_else(|| "未使用 systemd".to_string())
            ));
        }
        repair_enabled_routing_takeovers(state).await?;
        Ok(proxy_info_from_status(&status))
    })
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn routing_runtime_daemon_start() -> Result<crate::proxy::types::ProxyServerInfo, String> {
    Err("This helper build does not include remote routing daemon support".to_string())
}

#[cfg(feature = "proxy-runtime")]
pub fn routing_runtime_daemon_stop() -> Result<bool, String> {
    let state = routing_state()?;
    routing_runtime()?.block_on(async {
        disable_enabled_routing_takeovers(state).await?;
        if state.proxy_service.is_running().await {
            let _ = state.proxy_service.stop().await;
        }
        if let Err(error) = run_systemctl_user(&["disable", "--now", ROUTING_DAEMON_SERVICE_NAME]) {
            log::warn!("停止远程路由 systemd user service 失败，尝试 PID 回退: {error}");
        }
        let _ = stop_pid_file_daemon();
        let status = wait_for_routing_status(state, false).await?;
        if status.running {
            return Err("远程路由 daemon 仍在运行".to_string());
        }
        Ok(true)
    })
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn routing_runtime_daemon_stop() -> Result<bool, String> {
    Err("This helper build does not include remote routing daemon support".to_string())
}

#[cfg(feature = "proxy-runtime")]
pub fn routing_runtime_daemon_run() -> Result<(), String> {
    fs::create_dir_all(routing_daemon_runtime_dir())
        .map_err(|e| format!("创建远程路由运行目录失败: {e}"))?;
    fs::write(routing_daemon_pid_path(), std::process::id().to_string())
        .map_err(|e| format!("写入远程路由 PID 失败: {e}"))?;
    let state = routing_state()?;
    routing_runtime()?.block_on(async {
        let _info = state.proxy_service.start().await?;
        repair_enabled_routing_takeovers(state).await?;
        std::future::pending::<()>().await;
        #[allow(unreachable_code)]
        Ok(())
    })
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn routing_runtime_daemon_run() -> Result<(), String> {
    Err("This helper build does not include remote routing daemon support".to_string())
}

// Cloud sync keys belong to the host. The desktop never reads or changes them.
fn redact_sync_keys(settings: &mut crate::settings::AppSettings) {
    if let Some(sync) = &mut settings.webdav_sync {
        sync.encryption_key.clear();
    }
    if let Some(sync) = &mut settings.s3_sync {
        sync.encryption_key.clear();
    }
}

pub fn get_settings() -> crate::settings::AppSettings {
    let mut settings = crate::settings::get_settings_for_frontend();
    redact_sync_keys(&mut settings);
    settings
}

pub fn save_settings(settings_json: &str) -> Result<crate::settings::SettingsSaveResult, String> {
    let mut settings: crate::settings::AppSettings =
        serde_json::from_str(settings_json).map_err(|e| e.to_string())?;
    redact_sync_keys(&mut settings);
    let state = build_command_state()?;
    let _runtime_guard = auth_runtime()?.enter();
    crate::settings::save_settings_with_state(&state, settings)
}

pub fn get_app_config_dir() -> String {
    crate::config::get_app_config_dir()
        .to_string_lossy()
        .to_string()
}

pub fn set_app_config_dir(path: &str) -> Result<bool, String> {
    crate::app_store::set_app_config_dir_override_for_cli(Some(path)).map_err(|e| e.to_string())?;
    Ok(true)
}

pub fn list_profiles() -> Result<ProfilesResponse, String> {
    let state = build_command_state()?;
    let profiles = ProfileService::list(&state).map_err(|e| e.to_string())?;
    let current_ids = CurrentProfileIds {
        claude: state
            .db
            .get_current_profile_id(ProfileScope::Claude.as_str())
            .map_err(|e| e.to_string())?,
        claude_desktop: state
            .db
            .get_current_profile_id(ProfileScope::ClaudeDesktop.as_str())
            .map_err(|e| e.to_string())?,
        codex: state
            .db
            .get_current_profile_id(ProfileScope::Codex.as_str())
            .map_err(|e| e.to_string())?,
    };
    Ok(ProfilesResponse {
        profiles: profiles.into_iter().map(ProfileDto::from).collect(),
        current_ids,
    })
}

pub fn create_profile(name: &str, scope: &str) -> Result<ProfileDto, String> {
    let state = build_command_state()?;
    let scope = ProfileScope::parse(scope).map_err(|e| e.to_string())?;
    ProfileService::create(&state, name, scope)
        .map(ProfileDto::from)
        .map_err(|e| e.to_string())
}

pub fn update_profile(
    id: &str,
    name: Option<&str>,
    resnapshot: Option<bool>,
    scope: Option<&str>,
) -> Result<ProfileDto, String> {
    let state = build_command_state()?;
    let scope = scope
        .map(ProfileScope::parse)
        .transpose()
        .map_err(|e| e.to_string())?;
    ProfileService::update(
        &state,
        id,
        name.map(str::to_string),
        resnapshot.unwrap_or(false),
        scope,
    )
    .map(ProfileDto::from)
    .map_err(|e| e.to_string())
}

pub fn delete_profile(id: &str) -> Result<(), String> {
    let state = build_command_state()?;
    ProfileService::delete(&state, id).map_err(|e| e.to_string())
}

pub fn clear_current_profile(scope: &str) -> Result<(), String> {
    let state = build_command_state()?;
    let scope = ProfileScope::parse(scope).map_err(|e| e.to_string())?;
    state
        .db
        .set_current_profile_id(scope.as_str(), None)
        .map_err(|e| e.to_string())
}

pub fn apply_profile(id: &str, scope: &str) -> Result<Vec<String>, String> {
    #[cfg(feature = "proxy-runtime")]
    let state = routing_state()?.clone();
    #[cfg(not(feature = "proxy-runtime"))]
    let state = build_command_state()?;
    let scope = ProfileScope::parse(scope).map_err(|e| e.to_string())?;
    ProfileService::apply(&state, id, scope).map_err(|e| e.to_string())
}

pub fn get_common_config_snippet(app_type: &str) -> Result<Option<String>, String> {
    let db = Database::init().map_err(|e| e.to_string())?;
    db.get_config_snippet(&AppType::from_str(app_type).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
}

pub fn set_common_config_snippet(app_type: &str, snippet: &str) -> Result<(), String> {
    let state = build_command_state()?;
    let is_cleared = snippet.trim().is_empty();
    let old_snippet = state
        .db
        .get_config_snippet(&AppType::from_str(app_type).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;

    validate_common_config_snippet(app_type, snippet)?;

    if matches!(app_type, "claude" | "codex" | "gemini") {
        if let Some(legacy_snippet) = old_snippet
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            let app = AppType::from_str(app_type).map_err(|e| e.to_string())?;
            ProviderService::migrate_legacy_common_config_usage(&state, app, legacy_snippet)
                .map_err(|e| e.to_string())?;
        }
    }

    let value = if is_cleared {
        None
    } else {
        Some(snippet.to_string())
    };
    state
        .db
        .set_config_snippet(
            &AppType::from_str(app_type).map_err(|e| e.to_string())?,
            value,
        )
        .map_err(|e| e.to_string())?;
    state
        .db
        .set_config_snippet_cleared(
            &AppType::from_str(app_type).map_err(|e| e.to_string())?,
            is_cleared,
        )
        .map_err(|e| e.to_string())?;

    if matches!(app_type, "claude" | "codex" | "gemini") {
        let app = AppType::from_str(app_type).map_err(|e| e.to_string())?;
        ProviderService::sync_current_provider_for_app(&state, app).map_err(|e| e.to_string())?;
    }

    Ok(())
}

/// Kept only to return a stable error to older clients. v4 edits must use the
/// shared editor projection/ownership contract, not the retired text patcher.
pub fn update_toml_common_config_snippet(
    _config_toml: &str,
    _snippet_toml: &str,
    _enabled: bool,
) -> Result<String, String> {
    retired_upstream_command("common-update-toml")
}

fn retired_upstream_command<T>(command: &str) -> Result<T, String> {
    Err(format!(
        "该接口已被 v4.0.4 移除，未修改任何配置 (Unsupported retired command: {command}; no configuration was changed)"
    ))
}

pub fn extract_common_config_snippet(
    app_type: &str,
    settings_config: Option<&str>,
) -> Result<String, String> {
    let app = AppType::from_str(app_type).map_err(|e| e.to_string())?;
    if let Some(settings_config) = settings_config.filter(|value| !value.trim().is_empty()) {
        let settings: Value = serde_json::from_str(settings_config).map_err(|e| e.to_string())?;
        return ProviderService::extract_common_config_snippet_from_settings(app, &settings)
            .map_err(|e| e.to_string());
    }
    let state = build_command_state()?;
    ProviderService::extract_common_config_snippet(&state, app).map_err(|e| e.to_string())
}

fn parse_omo_variant(variant: &str) -> Result<&'static OmoVariant, String> {
    match variant {
        "omo" => Ok(&STANDARD),
        "omo-slim" => Ok(&SLIM),
        other => Err(format!("Unsupported OMO variant: {other}")),
    }
}

pub fn read_omo_local_file(variant: &str) -> Result<OmoLocalFileData, String> {
    let variant = parse_omo_variant(variant)?;
    OmoService::read_local_file(variant).map_err(|e| e.to_string())
}

pub fn get_current_omo_provider_id(variant: &str) -> Result<String, String> {
    let variant = parse_omo_variant(variant)?;
    let db = Database::init().map_err(|e| e.to_string())?;
    let provider = db
        .get_current_omo_provider(&AppType::OpenCode, variant.category)
        .map_err(|e| e.to_string())?;
    Ok(provider.map(|provider| provider.id).unwrap_or_default())
}

pub fn disable_current_omo(variant: &str) -> Result<(), String> {
    let variant = parse_omo_variant(variant)?;
    let state = build_command_state()?;
    let providers = state
        .db
        .get_all_providers(&AppType::OpenCode)
        .map_err(|e| e.to_string())?;
    for (id, provider) in &providers {
        if provider.category.as_deref() == Some(variant.category) {
            state
                .db
                .clear_omo_provider_current(&AppType::OpenCode, id, variant.category)
                .map_err(|e| e.to_string())?;
        }
    }
    OmoService::delete_config_file(variant).map_err(|e| e.to_string())?;
    Ok(())
}

fn validate_common_config_snippet(app_type: &str, snippet: &str) -> Result<(), String> {
    if snippet.trim().is_empty() {
        return Ok(());
    }
    match app_type {
        "claude" | "gemini" => serde_json::from_str::<Value>(snippet)
            .map(|_| ())
            .map_err(|e| format!("Common config JSON format error: {e}")),
        "codex" => snippet
            .parse::<toml_edit::DocumentMut>()
            .map(|_| ())
            .map_err(|e| format!("Common config TOML format error: {e}")),
        _ => Ok(()),
    }
}

pub fn webdav_test_connection(settings_json: &str, preserve: &str) -> Result<Value, String> {
    let settings: crate::settings::WebDavSyncSettings =
        serde_json::from_str(settings_json).map_err(|e| e.to_string())?;
    let preserve_empty = parse_bool(preserve)?;
    let resolved = resolve_webdav_password_for_request(
        settings,
        crate::settings::get_webdav_sync_settings(),
        preserve_empty,
    );
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime
        .block_on(crate::services::webdav_sync::check_connection(&resolved))
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "success": true,
        "message": "WebDAV connection ok"
    }))
}

pub fn webdav_save_settings(settings_json: &str, password_touched: &str) -> Result<Value, String> {
    let settings: crate::settings::WebDavSyncSettings =
        serde_json::from_str(settings_json).map_err(|e| e.to_string())?;
    let password_touched = parse_bool(password_touched)?;
    let existing = crate::settings::get_webdav_sync_settings();
    let mut sync_settings =
        resolve_webdav_password_for_request(settings, existing.clone(), !password_touched);
    if let Some(existing_settings) = existing {
        sync_settings.status = existing_settings.status;
    }
    sync_settings.normalize();
    sync_settings.validate().map_err(|e| e.to_string())?;
    crate::settings::set_webdav_sync_settings(Some(sync_settings)).map_err(|e| e.to_string())?;
    Ok(json!({ "success": true }))
}

pub fn webdav_upload() -> Result<Value, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let mut settings = require_enabled_webdav_settings()?;
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let result = runtime.block_on(crate::services::sync_protocol::run_with_sync_lock(
        crate::services::webdav_sync::upload(&db, &mut settings, false),
    ));
    map_webdav_sync_result(result, &mut settings, "manual")
}

pub fn webdav_download() -> Result<Value, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let db_for_sync = Arc::clone(&db);
    let mut settings = require_enabled_webdav_settings()?;
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let mut value = map_webdav_sync_result(
        runtime.block_on(crate::services::sync_protocol::run_with_sync_lock(
            crate::services::webdav_sync::download(&db, &mut settings),
        )),
        &mut settings,
        "manual",
    )?;
    attach_cli_warning(&mut value, run_cli_post_import_sync(db_for_sync).err());
    Ok(value)
}

pub fn webdav_download_preflight(
) -> Result<crate::remote_restore_preflight::RestorePreflightReport, String> {
    let settings = require_enabled_webdav_settings()?;
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime
        .block_on(crate::services::sync_protocol::run_with_sync_lock(
            crate::services::webdav_sync::preflight_download(&settings),
        ))
        .map_err(|e| e.to_string())
}

pub fn webdav_download_with_mode(
    mode: crate::remote_restore_preflight::RestoreMode,
) -> Result<Value, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let db_for_sync = Arc::clone(&db);
    let mut settings = require_enabled_webdav_settings()?;
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let mut value = map_webdav_sync_result(
        runtime.block_on(crate::services::sync_protocol::run_with_sync_lock(
            crate::services::webdav_sync::download_with_restore_mode(&db, &mut settings, mode),
        )),
        &mut settings,
        "manual",
    )?;
    attach_cli_warning(&mut value, run_cli_post_import_sync(db_for_sync).err());
    Ok(value)
}

pub fn webdav_fetch_remote_info() -> Result<Value, String> {
    let settings = require_enabled_webdav_settings()?;
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let info = runtime
        .block_on(crate::services::webdav_sync::fetch_remote_info(&settings))
        .map_err(|e| e.to_string())?;
    Ok(info.unwrap_or_else(|| json!({ "empty": true })))
}

pub fn s3_test_connection(settings_json: &str, preserve: &str) -> Result<Value, String> {
    let settings: crate::settings::S3SyncSettings =
        serde_json::from_str(settings_json).map_err(|e| e.to_string())?;
    let preserve_empty = parse_bool(preserve)?;
    let resolved = resolve_s3_secret_for_request(
        settings,
        crate::settings::get_s3_sync_settings(),
        preserve_empty,
    );
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime
        .block_on(crate::services::s3_sync::check_connection(&resolved))
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "success": true,
        "message": "S3 connection ok"
    }))
}

pub fn s3_save_settings(settings_json: &str, password_touched: &str) -> Result<Value, String> {
    let settings: crate::settings::S3SyncSettings =
        serde_json::from_str(settings_json).map_err(|e| e.to_string())?;
    let password_touched = parse_bool(password_touched)?;
    let existing = crate::settings::get_s3_sync_settings();
    let mut sync_settings =
        resolve_s3_secret_for_request(settings, existing.clone(), !password_touched);
    if let Some(existing_settings) = existing {
        sync_settings.status = existing_settings.status;
    }
    sync_settings.normalize();
    sync_settings.validate().map_err(|e| e.to_string())?;
    crate::settings::set_s3_sync_settings(Some(sync_settings)).map_err(|e| e.to_string())?;
    Ok(json!({ "success": true }))
}

pub fn s3_upload() -> Result<Value, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let mut settings = require_enabled_s3_settings()?;
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let result = runtime.block_on(crate::services::sync_protocol::run_with_sync_lock(
        crate::services::s3_sync::upload(&db, &mut settings, false),
    ));
    map_s3_sync_result(result, &mut settings, "manual")
}

pub fn s3_download() -> Result<Value, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let db_for_sync = Arc::clone(&db);
    let mut settings = require_enabled_s3_settings()?;
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let mut value = map_s3_sync_result(
        runtime.block_on(crate::services::sync_protocol::run_with_sync_lock(
            crate::services::s3_sync::download(&db, &mut settings),
        )),
        &mut settings,
        "manual",
    )?;
    attach_cli_warning(&mut value, run_cli_post_import_sync(db_for_sync).err());
    Ok(value)
}

pub fn s3_download_preflight(
) -> Result<crate::remote_restore_preflight::RestorePreflightReport, String> {
    let settings = require_enabled_s3_settings()?;
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime
        .block_on(crate::services::sync_protocol::run_with_sync_lock(
            crate::services::s3_sync::preflight_download(&settings),
        ))
        .map_err(|e| e.to_string())
}

pub fn s3_download_with_mode(
    mode: crate::remote_restore_preflight::RestoreMode,
) -> Result<Value, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let db_for_sync = Arc::clone(&db);
    let mut settings = require_enabled_s3_settings()?;
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let mut value = map_s3_sync_result(
        runtime.block_on(crate::services::sync_protocol::run_with_sync_lock(
            crate::services::s3_sync::download_with_restore_mode(&db, &mut settings, mode),
        )),
        &mut settings,
        "manual",
    )?;
    attach_cli_warning(&mut value, run_cli_post_import_sync(db_for_sync).err());
    Ok(value)
}

pub fn s3_fetch_remote_info() -> Result<Value, String> {
    let settings = require_enabled_s3_settings()?;
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let info = runtime
        .block_on(crate::services::s3_sync::fetch_remote_info(&settings))
        .map_err(|e| e.to_string())?;
    Ok(info.unwrap_or_else(|| json!({ "empty": true })))
}

fn resolve_webdav_password_for_request(
    mut incoming: crate::settings::WebDavSyncSettings,
    existing: Option<crate::settings::WebDavSyncSettings>,
    preserve_empty_password: bool,
) -> crate::settings::WebDavSyncSettings {
    incoming.encryption_key.clear();
    if let Some(existing_settings) = existing {
        incoming.encryption_key = existing_settings.encryption_key;
        if preserve_empty_password && incoming.password.is_empty() {
            incoming.password = existing_settings.password;
        }
    }
    incoming
}

fn resolve_s3_secret_for_request(
    mut incoming: crate::settings::S3SyncSettings,
    existing: Option<crate::settings::S3SyncSettings>,
    preserve_empty_secret: bool,
) -> crate::settings::S3SyncSettings {
    incoming.encryption_key.clear();
    if let Some(existing_settings) = existing {
        incoming.encryption_key = existing_settings.encryption_key;
        if preserve_empty_secret && incoming.secret_access_key.is_empty() {
            incoming.secret_access_key = existing_settings.secret_access_key;
        }
    }
    incoming
}

fn require_enabled_webdav_settings() -> Result<crate::settings::WebDavSyncSettings, String> {
    let settings = crate::settings::get_webdav_sync_settings()
        .ok_or_else(|| "WebDAV sync is not configured.".to_string())?;
    if !settings.enabled {
        return Err("WebDAV sync is disabled.".to_string());
    }
    Ok(settings)
}

fn require_enabled_s3_settings() -> Result<crate::settings::S3SyncSettings, String> {
    let settings = crate::settings::get_s3_sync_settings()
        .ok_or_else(|| "S3 sync is not configured.".to_string())?;
    if !settings.enabled {
        return Err("S3 sync is disabled.".to_string());
    }
    Ok(settings)
}

fn map_webdav_sync_result(
    result: Result<Value, crate::AppError>,
    settings: &mut crate::settings::WebDavSyncSettings,
    source: &str,
) -> Result<Value, String> {
    match result {
        Ok(value) => Ok(value),
        Err(error) => {
            settings.status.last_error = Some(error.to_string());
            settings.status.last_error_source = Some(source.to_string());
            let _ = crate::settings::update_webdav_sync_status(settings.status.clone());
            Err(error.to_string())
        }
    }
}

fn map_s3_sync_result(
    result: Result<Value, crate::AppError>,
    settings: &mut crate::settings::S3SyncSettings,
    source: &str,
) -> Result<Value, String> {
    match result {
        Ok(value) => Ok(value),
        Err(error) => {
            settings.status.last_error = Some(error.to_string());
            settings.status.last_error_source = Some(source.to_string());
            let _ = crate::settings::update_s3_sync_status(settings.status.clone());
            Err(error.to_string())
        }
    }
}

fn run_cli_post_import_sync(db: Arc<Database>) -> Result<(), String> {
    let state = build_remote_app_state(db);
    crate::services::restore::sync_restored_state(&state).map_err(|e| e.to_string())
}

fn attach_cli_warning(value: &mut Value, warning: Option<String>) {
    if let Some(message) = warning {
        if let Some(object) = value.as_object_mut() {
            object.insert("warning".to_string(), Value::String(message));
        }
    }
}

pub fn migrate_skill_storage(
    target: &str,
) -> Result<crate::services::skill::MigrationResult, String> {
    let target = parse_skill_storage_location(target)?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    SkillService::migrate_storage(&db, target).map_err(|e| e.to_string())
}

pub fn apply_claude_plugin_config(official: &str) -> Result<bool, String> {
    let official = parse_bool(official)?;
    if official {
        crate::claude_plugin::clear_claude_config().map_err(|e| e.to_string())
    } else {
        crate::claude_plugin::write_claude_config().map_err(|e| e.to_string())
    }
}

pub fn set_claude_onboarding_skip(enabled: &str) -> Result<bool, String> {
    if parse_bool(enabled)? {
        crate::claude_mcp::set_has_completed_onboarding().map_err(|e| e.to_string())
    } else {
        crate::claude_mcp::clear_has_completed_onboarding().map_err(|e| e.to_string())
    }
}

fn parse_skill_storage_location(value: &str) -> Result<SkillStorageLocation, String> {
    match value {
        "cc_switch" => Ok(SkillStorageLocation::CcSwitch),
        "unified" => Ok(SkillStorageLocation::Unified),
        _ => Err(format!("Unsupported skill storage location: {value}")),
    }
}

fn parse_bool(value: &str) -> Result<bool, String> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("Expected boolean true or false, got: {value}")),
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatePayload {
    pub providers: serde_json::Value,
    pub current_provider_id: String,
}

pub fn tool_versions(
    tools_json: &str,
) -> Result<Vec<crate::tool_environment::ToolVersion>, String> {
    let tools: Option<Vec<String>> = if tools_json.trim().is_empty() || tools_json == "-" {
        None
    } else {
        Some(serde_json::from_str(tools_json).map_err(|e| e.to_string())?)
    };
    let should_repair_claude_path = match tools.as_ref() {
        None => true,
        Some(requested) => requested.iter().any(|tool| tool == "claude"),
    };
    if should_repair_claude_path {
        let _ = crate::tool_environment::repair_remote_tool_shell_path_after_install(vec![
            "claude".to_string(),
        ]);
    }
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime.block_on(crate::tool_environment::get_tool_versions(tools, None))
}

pub fn run_tool_lifecycle_action(tools_json: &str, action: &str) -> Result<(), String> {
    let tools: Vec<String> = if tools_json.trim().is_empty() || tools_json == "-" {
        Vec::new()
    } else {
        serde_json::from_str(tools_json).map_err(|e| e.to_string())?
    };
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime.block_on(crate::tool_environment::run_tool_lifecycle_action(
        crate::tool_environment::ToolLifecycleProgress::noop(),
        tools.clone(),
        action.to_string(),
        None,
        None,
        None,
        None,
        None,
    ))?;

    if action == "install" {
        crate::tool_environment::repair_remote_tool_shell_path_after_install(tools)?;
    }

    Ok(())
}

pub fn probe_tool_installations(
    tools_json: &str,
) -> Result<Vec<crate::tool_environment::ToolInstallationReport>, String> {
    let tools: Vec<String> = if tools_json.trim().is_empty() || tools_json == "-" {
        Vec::new()
    } else {
        serde_json::from_str(tools_json).map_err(|e| e.to_string())?
    };
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime.block_on(crate::tool_environment::probe_tool_installations(
        tools, None, None, None,
    ))
}

pub fn list_tool_installations(
    tools_json: &str,
) -> Result<Vec<crate::tool_environment::ToolInstallationOverview>, String> {
    let tools: Vec<String> = if tools_json.trim().is_empty() || tools_json == "-" {
        Vec::new()
    } else {
        serde_json::from_str(tools_json).map_err(|e| e.to_string())?
    };
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime.block_on(crate::tool_environment::list_tool_installations(tools))
}

pub fn list_sessions() -> Result<Vec<crate::session_manager::SessionMeta>, String> {
    Ok(crate::session_manager::scan_sessions())
}

pub fn session_messages(
    provider_id: &str,
    source_path: &str,
) -> Result<Vec<crate::session_manager::SessionMessage>, String> {
    crate::session_manager::load_messages(provider_id, source_path)
}

pub fn delete_session(
    provider_id: &str,
    session_id: &str,
    source_path: &str,
) -> Result<bool, String> {
    crate::session_manager::delete_session(provider_id, session_id, source_path)
}

pub fn delete_sessions(
    items_json: &str,
) -> Result<Vec<crate::session_manager::DeleteSessionOutcome>, String> {
    let items: Vec<crate::session_manager::DeleteSessionRequest> =
        serde_json::from_str(items_json).map_err(|e| e.to_string())?;
    Ok(crate::session_manager::delete_sessions(&items))
}

fn parse_hermes_memory_kind(kind: &str) -> Result<crate::hermes_config::MemoryKind, String> {
    serde_json::from_value(json!(kind)).map_err(|e| e.to_string())
}

pub fn get_hermes_memory(kind: &str) -> Result<String, String> {
    let kind = parse_hermes_memory_kind(kind)?;
    crate::hermes_config::read_memory(kind).map_err(|e| e.to_string())
}

pub fn set_hermes_memory(kind: &str, content: &str) -> Result<(), String> {
    let kind = parse_hermes_memory_kind(kind)?;
    crate::hermes_config::write_memory(kind, content).map_err(|e| e.to_string())
}

pub fn get_hermes_memory_limits() -> Result<crate::hermes_config::HermesMemoryLimits, String> {
    crate::hermes_config::read_memory_limits().map_err(|e| e.to_string())
}

pub fn get_hermes_model_config() -> Result<Option<crate::hermes_config::HermesModelConfig>, String>
{
    crate::hermes_config::get_model_config().map_err(|e| e.to_string())
}

pub fn set_hermes_memory_enabled(
    kind: &str,
    enabled: bool,
) -> Result<crate::hermes_config::HermesWriteOutcome, String> {
    let kind = parse_hermes_memory_kind(kind)?;
    crate::hermes_config::set_memory_enabled(kind, enabled).map_err(|e| e.to_string())
}

fn config_only(app: &AppType) -> bool {
    matches!(
        app,
        AppType::Kimi
            | AppType::Agy
            | AppType::ClaudeDesktop
            | AppType::Copilot
            | AppType::WorkBuddy
            | AppType::Codebuddy
            | AppType::ZCode
            | AppType::Qoder
            | AppType::Dsh
    )
}

fn custom_config(app: &AppType, row: &Provider) -> bool {
    use crate::services::provider::{agy_direct, copilot_direct};
    if row.has_official_category()
        || crate::provider_kind::ProviderKind::declared(row).is_some()
        || row
            .meta
            .as_ref()
            .and_then(|meta| meta.auth_binding.as_ref())
            .is_some_and(|binding| {
                matches!(
                    binding.source,
                    crate::provider::AuthBindingSource::ManagedAccount
                )
            })
    {
        return false;
    }
    match app {
        AppType::Kimi => !crate::kimi_config::is_official_provider(&row.settings_config),
        AppType::Agy => {
            !agy_direct::is_official(row)
                && row
                    .settings_config
                    .pointer("/env/GEMINI_API_KEY")
                    .and_then(Value::as_str)
                    .is_some_and(|key| !key.trim().is_empty())
        }
        AppType::Copilot => !copilot_direct::is_official(row),
        AppType::ClaudeDesktop => {
            !crate::claude_desktop_config::is_official_provider(row)
                && !crate::claude_desktop_config::needs_routing(row)
        }
        AppType::ZCode => !crate::zcode_config::is_zcode_managed_provider_id(&row.id),
        AppType::Dsh => row.id != "deepseek-official",
        _ => true,
    }
}

fn check_config_edit(
    app: &AppType,
    existing: Option<&Provider>,
    row: &Provider,
) -> Result<(), String> {
    if !config_only(app) {
        return Ok(());
    }
    if !custom_config(app, row) || existing.is_some_and(|old| !custom_config(app, old)) {
        return Err("Only custom provider configurations are supported remotely".into());
    }
    if crate::services::provider_secrets::has_unresolved_provider_secret(app, row) {
        return Err("Cannot restore a redacted provider credential".into());
    }
    Ok(())
}

pub fn list_providers(app: AppType) -> Result<serde_json::Value, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    let mut providers =
        ProviderService::list_with_accounts(&state, app.clone(), !config_only(&app))
            .map_err(|e| e.to_string())?;
    if config_only(&app) {
        providers.retain(|_, row| custom_config(&app, row));
    }
    let mut value = serde_json::to_value(providers).map_err(|e| e.to_string())?;
    redact_provider_map_secret_values(&mut value, Some(&app));
    Ok(value)
}

pub fn current_provider(app: AppType) -> Result<String, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    if app == AppType::Qoder {
        return crate::services::provider::qoder::current(false).map_err(|e| e.to_string());
    }
    let id = ProviderService::current(&state, app.clone()).map_err(|e| e.to_string())?;
    if config_only(&app)
        && !id.is_empty()
        && state
            .db
            .get_provider_by_id(&id, &app)
            .map_err(|e| e.to_string())?
            .is_none_or(|row| !custom_config(&app, &row))
    {
        return Ok(String::new());
    }
    Ok(id)
}

pub fn provider_state(app: AppType) -> Result<ProviderStatePayload, String> {
    Ok(ProviderStatePayload {
        providers: list_providers(app.clone())?,
        current_provider_id: current_provider(app)?,
    })
}

pub fn switch_provider(app: AppType, id: &str) -> Result<crate::services::SwitchResult, String> {
    #[cfg(feature = "proxy-runtime")]
    let state = routing_state()?.clone();
    #[cfg(not(feature = "proxy-runtime"))]
    let state = build_command_state()?;
    // The shared service chooses direct vs route mode and holds the shared app
    // lock. Do not bypass it using the legacy enabled flag or live pointer.
    ProviderService::switch(&state, app, id).map_err(|e| e.to_string())
}

pub fn add_provider(app: AppType, provider_json: &str, add_to_live: bool) -> Result<bool, String> {
    let mut provider: Provider = serde_json::from_str(provider_json).map_err(|e| e.to_string())?;
    restore_provider_toml(&app, None, &mut provider.settings_config)?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    if config_only(&app) {
        let existing = state
            .db
            .get_provider_by_id(&provider.id, &app)
            .map_err(|e| e.to_string())?;
        check_config_edit(&app, existing.as_ref(), &provider)?;
        if existing.is_some() {
            return Err("Provider already exists".into());
        }
    }
    if app == AppType::Agy && add_to_live {
        return crate::services::provider::agy_direct::save_config(&state, None, provider, None)
            .map(|_| true)
            .map_err(|e| e.to_string());
    }
    ProviderService::add(&state, app, provider, add_to_live).map_err(|e| e.to_string())
}

pub fn update_provider(
    app: AppType,
    provider_json: &str,
    original_id: Option<&str>,
) -> Result<bool, String> {
    let mut provider: Provider = serde_json::from_str(provider_json).map_err(|e| e.to_string())?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    let provider_id = original_id.unwrap_or(provider.id.as_str());
    let existing_provider = state
        .db
        .get_provider_by_id(provider_id, &app)
        .map_err(|e| e.to_string())?;
    restore_provider_toml(
        &app,
        existing_provider.as_ref().map(|row| &row.settings_config),
        &mut provider.settings_config,
    )?;
    if let Some(row) = existing_provider.as_ref() {
        restore_redacted_secret_values(row, &mut provider).map_err(|e| e.to_string())?;
    }
    if config_only(&app) && existing_provider.is_none() {
        return Err("Provider no longer exists".into());
    }
    check_config_edit(&app, existing_provider.as_ref(), &provider)?;
    if app == AppType::Agy && original_id.is_none_or(|id| id == provider.id) {
        return crate::services::provider::agy_direct::save_config(&state, None, provider, None)
            .map(|_| true)
            .map_err(|e| e.to_string());
    }
    ProviderService::update(&state, app, original_id, provider).map_err(|e| e.to_string())
}

/// 远端编辑器显示内容：与 desktop 的 `get_provider_editor_view` 共用同一投影逻辑
/// （`ProviderService::editor_view` / `editor_category`）。返回前按 provider 读取
/// 路径统一脱敏，避免把远端 live 里的密钥带进桌面端。
pub fn editor_view(
    app: AppType,
    settings_config_json: &str,
    options_json: &str,
) -> Result<serde_json::Value, String> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct EditorViewOptions {
        #[serde(default)]
        category: Option<String>,
        #[serde(default)]
        provider_id: Option<String>,
        #[serde(default)]
        meta: Option<crate::provider::ProviderMeta>,
    }

    let mut settings_config: serde_json::Value =
        serde_json::from_str(settings_config_json).map_err(|e| e.to_string())?;
    let options: EditorViewOptions =
        serde_json::from_str(options_json).map_err(|e| e.to_string())?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    if let Some(id) = options.provider_id.as_deref() {
        if let Some(row) = state
            .db
            .get_provider_by_id(id, &app)
            .map_err(|e| e.to_string())?
        {
            if config_only(&app) && !custom_config(&app, &row) {
                return Err("Only custom provider configurations are supported remotely".into());
            }
            restore_provider_toml(&app, Some(&row.settings_config), &mut settings_config)?;
            restore_redacted_secret_values_for(&row.settings_config, &mut settings_config)
                .map_err(|e| e.to_string())?;
        }
    }
    let category = ProviderService::editor_category(
        &state,
        &app,
        options.provider_id.as_deref(),
        options.category,
    )
    .map_err(|e| e.to_string())?;
    let mut view = ProviderService::editor_view_with_meta(
        &state,
        app.clone(),
        &settings_config,
        category.as_deref(),
        options.provider_id.as_deref(),
        options.meta.as_ref(),
    )
    .map_err(|e| e.to_string())?;
    redact_provider_toml(&app, &mut view.settings);
    redact_secret_values(&mut view.settings);
    for field in &mut view.inactive {
        redact_inactive_provider_field(&field.path, &mut field.value, uses_provider_toml(&app));
    }
    serde_json::to_value(view).map_err(|e| e.to_string())
}

/// 编辑器保存上下文里的 `base`/`draft` 是从远端读出的脱敏内容；写回前按库里
/// 那一行还原被替换的密钥，保证三方比较比的是真值。与 provider 回写路径用同一
/// 套恢复逻辑（只回填仍是哨兵值的字段，用户真正改过的值不会被覆盖）。
fn restore_editor_save_secrets(
    state: &AppState,
    app: &AppType,
    existing: Option<&Provider>,
    provider: &mut Provider,
    editor: &mut EditorSave,
) -> Result<(), String> {
    let row_settings = existing.map(|row| &row.settings_config);
    if let Some(draft) = editor.draft.as_mut() {
        restore_provider_toml(app, row_settings, draft)?;
        if let Some(row) = row_settings {
            restore_redacted_secret_values_for(row, draft).map_err(|e| e.to_string())?;
        }
    }
    if has_provider_toml_placeholder(app, &editor.base)
        || has_provider_toml_placeholder(app, &provider.settings_config)
    {
        let empty = serde_json::Value::Object(serde_json::Map::new());
        let source = row_settings.or(editor.draft.as_ref()).unwrap_or(&empty);
        let projection = ProviderService::editor_view_with_meta(
            state,
            app.clone(),
            source,
            existing.unwrap_or(provider).category.as_deref(),
            existing.map(|row| row.id.as_str()),
            existing.unwrap_or(provider).meta.as_ref(),
        )
        .map_err(|_| "Remote provider TOML could not be read for credential restoration")?;
        for settings in [&mut editor.base, &mut provider.settings_config] {
            if restore_provider_toml(app, Some(&projection.settings), settings).is_err() {
                restore_provider_toml(app, row_settings, settings)?;
            }
        }
    }
    if let Some(row) = existing {
        restore_redacted_secret_values_for(&row.settings_config, &mut editor.base)
            .map_err(|e| e.to_string())?;
        restore_redacted_secret_values(row, provider).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 远端按编辑器上下文新增供应商：走 desktop 同一套 `add_from_editor`
/// （行与 live 的失败保护由它内部的 `keep_row_if_written` 负责）。
pub fn add_provider_from_editor(
    app: AppType,
    provider_json: &str,
    add_to_live: bool,
    editor_save_json: &str,
) -> Result<bool, String> {
    let mut provider: Provider = serde_json::from_str(provider_json).map_err(|e| e.to_string())?;
    let mut editor: EditorSave =
        serde_json::from_str(editor_save_json).map_err(|e| e.to_string())?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    let existing = state
        .db
        .get_provider_by_id(&provider.id, &app)
        .map_err(|e| e.to_string())?;
    restore_editor_save_secrets(&state, &app, existing.as_ref(), &mut provider, &mut editor)?;
    check_config_edit(&app, existing.as_ref(), &provider)?;
    if config_only(&app) && existing.is_some() {
        return Err("Provider already exists".into());
    }
    if app == AppType::Agy && add_to_live {
        return crate::services::provider::agy_direct::save_config(
            &state,
            None,
            provider,
            Some(editor),
        )
        .map(|_| true)
        .map_err(|e| e.to_string());
    }
    ProviderService::add_from_editor(&state, app, provider, add_to_live, Some(editor))
        .map_err(|e| e.to_string())
}

/// 远端按编辑器上下文保存供应商：与 desktop 的 `update_provider` 一致，先把
/// provider 行和 `base`/`draft` 里的脱敏哨兵按库里那一行还原，再走共享服务。
pub fn update_provider_from_editor(
    app: AppType,
    provider_json: &str,
    original_id: Option<&str>,
    editor_save_json: &str,
) -> Result<bool, String> {
    let mut provider: Provider = serde_json::from_str(provider_json).map_err(|e| e.to_string())?;
    let mut editor: EditorSave =
        serde_json::from_str(editor_save_json).map_err(|e| e.to_string())?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    let provider_id = original_id.unwrap_or(provider.id.as_str());
    let existing = state
        .db
        .get_provider_by_id(provider_id, &app)
        .map_err(|e| e.to_string())?;
    restore_editor_save_secrets(&state, &app, existing.as_ref(), &mut provider, &mut editor)?;
    if config_only(&app) && existing.is_none() {
        return Err("Provider no longer exists".into());
    }
    check_config_edit(&app, existing.as_ref(), &provider)?;
    if app == AppType::Agy && original_id.is_none_or(|id| id == provider.id) {
        return crate::services::provider::agy_direct::save_config(
            &state,
            None,
            provider,
            Some(editor),
        )
        .map(|_| true)
        .map_err(|e| e.to_string());
    }
    ProviderService::update_from_editor(&state, app, original_id, provider, Some(editor))
        .map_err(|e| e.to_string())
}

pub fn delete_provider(app: AppType, id: &str) -> Result<bool, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    ProviderService::delete(&state, app, id)
        .map(|_| true)
        .map_err(|e| e.to_string())
}

pub fn remove_provider_from_live_config(app: AppType, id: &str) -> Result<bool, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    ProviderService::remove_from_live_config(&state, app, id)
        .map(|_| true)
        .map_err(|e| e.to_string())
}

pub fn live_provider_ids(app: AppType) -> Result<Vec<String>, String> {
    match app {
        AppType::Pi | AppType::Omp => crate::services::pi_state::PiStateService::current_for_app(
            &build_command_state()?,
            &app,
        )
        .map(|s| s.enabled_provider_ids)
        .map_err(|e| e.to_string()),
        AppType::OpenCode => crate::opencode_config::get_providers()
            .map(|providers| providers.keys().cloned().collect())
            .map_err(|e| e.to_string()),
        AppType::OpenClaw => crate::openclaw_config::get_providers()
            .map(|providers| providers.keys().cloned().collect())
            .map_err(|e| e.to_string()),
        AppType::Hermes => crate::hermes_config::get_providers()
            .map(|providers| providers.keys().cloned().collect())
            .map_err(|e| e.to_string()),
        _ => Err(format!(
            "App {} does not support live provider IDs",
            app.as_str()
        )),
    }
}

pub fn stream_check_provider(
    app: AppType,
    provider_id: &str,
) -> Result<crate::services::stream_check::StreamCheckResult, String> {
    let state = build_command_state()?;
    let providers = state
        .db
        .get_all_providers(&app)
        .map_err(|e| e.to_string())?;
    let provider = providers
        .get(provider_id)
        .ok_or_else(|| format!("供应商 {provider_id} 不存在"))?;
    auth_runtime()?
        .block_on(
            crate::services::stream_check::StreamCheckService::check_provider(
                &app,
                provider,
                COPILOT_AUTH_MANAGER.as_ref(),
            ),
        )
        .map_err(|e| e.to_string())
}

// Real-model test settings were removed upstream. Do not reintroduce a helper-
// only settings store, or report that a setting was saved when it has no effect.
pub fn get_stream_check_config() -> Result<Value, String> {
    retired_upstream_command("stream-check config")
}

pub fn save_stream_check_config(_config_json: &str) -> Result<bool, String> {
    retired_upstream_command("stream-check set-config")
}

pub fn get_log_config() -> Result<crate::proxy::types::LogConfig, String> {
    let db = Database::init().map_err(|e| e.to_string())?;
    db.get_log_config().map_err(|e| e.to_string())
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageQueryParams {
    pub start_date: Option<i64>,
    pub end_date: Option<i64>,
    pub app_type: Option<String>,
    pub provider_name: Option<String>,
    pub model: Option<String>,
}

fn parse_usage_params(params_json: &str) -> Result<UsageQueryParams, String> {
    if params_json.trim().is_empty() || params_json == "-" {
        return Ok(UsageQueryParams::default());
    }
    serde_json::from_str(params_json).map_err(|e| e.to_string())
}

pub fn usage_summary(
    params_json: &str,
) -> Result<crate::services::usage_stats::UsageSummary, String> {
    let params = parse_usage_params(params_json)?;
    let db = Database::init().map_err(|e| e.to_string())?;
    db.get_usage_summary(
        params.start_date,
        params.end_date,
        params.app_type.as_deref(),
        params.provider_name.as_deref(),
        params.model.as_deref(),
    )
    .map_err(|e| e.to_string())
}

pub fn usage_summary_by_app(
    params_json: &str,
) -> Result<Vec<crate::services::usage_stats::UsageSummaryByApp>, String> {
    let params = parse_usage_params(params_json)?;
    let db = Database::init().map_err(|e| e.to_string())?;
    db.get_usage_summary_by_app(
        params.start_date,
        params.end_date,
        params.provider_name.as_deref(),
        params.model.as_deref(),
    )
    .map_err(|e| e.to_string())
}

pub fn usage_trends(
    params_json: &str,
) -> Result<Vec<crate::services::usage_stats::DailyStats>, String> {
    let params = parse_usage_params(params_json)?;
    let db = Database::init().map_err(|e| e.to_string())?;
    db.get_daily_trends(
        params.start_date,
        params.end_date,
        params.app_type.as_deref(),
        params.provider_name.as_deref(),
        params.model.as_deref(),
    )
    .map_err(|e| e.to_string())
}

pub fn usage_provider_stats(
    params_json: &str,
) -> Result<Vec<crate::services::usage_stats::ProviderStats>, String> {
    let params = parse_usage_params(params_json)?;
    let db = Database::init().map_err(|e| e.to_string())?;
    db.get_provider_stats(
        params.start_date,
        params.end_date,
        params.app_type.as_deref(),
        params.provider_name.as_deref(),
        params.model.as_deref(),
    )
    .map_err(|e| e.to_string())
}

pub fn usage_model_stats(
    params_json: &str,
) -> Result<Vec<crate::services::usage_stats::ModelStats>, String> {
    let params = parse_usage_params(params_json)?;
    let db = Database::init().map_err(|e| e.to_string())?;
    db.get_model_stats(
        params.start_date,
        params.end_date,
        params.app_type.as_deref(),
        params.provider_name.as_deref(),
        params.model.as_deref(),
    )
    .map_err(|e| e.to_string())
}

pub fn usage_request_logs(
    filters_json: &str,
    page: u32,
    page_size: u32,
) -> Result<crate::services::usage_stats::PaginatedLogs, String> {
    let filters: crate::services::usage_stats::LogFilters =
        if filters_json.trim().is_empty() || filters_json == "-" {
            Default::default()
        } else {
            serde_json::from_str(filters_json).map_err(|e| e.to_string())?
        };
    let db = Database::init().map_err(|e| e.to_string())?;
    db.get_request_logs(&filters, page, page_size)
        .map_err(|e| e.to_string())
}

pub fn usage_request_detail(
    request_id: &str,
) -> Result<Option<crate::services::usage_stats::RequestLogDetail>, String> {
    let db = Database::init().map_err(|e| e.to_string())?;
    db.get_request_detail(request_id).map_err(|e| e.to_string())
}

pub fn usage_data_sources() -> Result<Vec<crate::services::session_usage::DataSourceSummary>, String>
{
    let db = Database::init().map_err(|e| e.to_string())?;
    crate::services::session_usage::get_data_source_breakdown(&db).map_err(|e| e.to_string())
}

pub fn usage_sync_session() -> Result<crate::services::session_usage::SessionSyncResult, String> {
    let db = Database::init().map_err(|e| e.to_string())?;
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let _guard = crate::services::session_usage::session_sync_mutex()
            .lock()
            .await;
        Ok(crate::services::session_usage::sync_all_unlocked(&db))
    })
}

pub fn usage_rebuild_codex() -> Result<crate::services::session_usage::SessionSyncResult, String> {
    let db = Database::init().map_err(|e| e.to_string())?;
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let _guard = crate::services::session_usage::session_sync_mutex()
            .lock()
            .await;
        db.backup_database_file().map_err(|e| e.to_string())?;
        db.reset_codex_usage().map_err(|e| e.to_string())?;
        let result = crate::services::session_usage_codex::sync_codex_usage(&db);
        crate::usage_events::notify_log_recorded();
        result.map_err(|e| e.to_string())
    })
}

pub fn usage_model_pricing() -> Result<Vec<crate::services::model_pricing::ModelPricingInfo>, String>
{
    let db = Database::init().map_err(|e| e.to_string())?;
    crate::services::model_pricing::get_model_pricing(&db).map_err(|e| e.to_string())
}

pub fn usage_update_model_pricing(
    model_id: &str,
    display_name: &str,
    input_cost: &str,
    output_cost: &str,
    cache_read_cost: &str,
    cache_creation_cost: &str,
) -> Result<(), String> {
    let db = Database::init().map_err(|e| e.to_string())?;
    crate::services::model_pricing::update_model_pricing(
        &db,
        crate::services::model_pricing::ModelPricingInfo {
            model_id: model_id.to_string(),
            display_name: display_name.to_string(),
            input_cost_per_million: input_cost.to_string(),
            output_cost_per_million: output_cost.to_string(),
            cache_read_cost_per_million: cache_read_cost.to_string(),
            cache_creation_cost_per_million: cache_creation_cost.to_string(),
        },
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

pub fn usage_delete_model_pricing(model_id: &str) -> Result<(), String> {
    let db = Database::init().map_err(|e| e.to_string())?;
    crate::services::model_pricing::delete_model_pricing(&db, model_id).map_err(|e| e.to_string())
}

pub fn usage_update_model_pricing_batch(entries_json: &str) -> Result<usize, String> {
    let entries: Vec<crate::services::model_pricing::ModelPricingInfo> =
        serde_json::from_str(entries_json).map_err(|e| e.to_string())?;
    let db = Database::init().map_err(|e| e.to_string())?;
    crate::services::model_pricing::update_model_pricing_batch(&db, entries)
        .map_err(|e| e.to_string())
}

pub fn usage_models_dev_state() -> Result<crate::services::model_pricing::ModelsDevSyncState, String>
{
    let db = Database::init().map_err(|e| e.to_string())?;
    crate::services::model_pricing::get_models_dev_sync_state(&db).map_err(|e| e.to_string())
}

pub fn usage_models_dev_save(config_json: &str) -> Result<(), String> {
    let config: crate::services::model_pricing::ModelsDevSyncConfig =
        serde_json::from_str(config_json).map_err(|e| e.to_string())?;
    let db = Database::init().map_err(|e| e.to_string())?;
    crate::services::model_pricing::save_models_dev_sync_config(&db, config)
        .map_err(|e| e.to_string())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelsDevSyncResultInput {
    synced_at: Option<i64>,
    error: Option<String>,
}

pub fn usage_models_dev_record(result_json: &str) -> Result<(), String> {
    let result: ModelsDevSyncResultInput =
        serde_json::from_str(result_json).map_err(|e| e.to_string())?;
    let db = Database::init().map_err(|e| e.to_string())?;
    crate::services::model_pricing::record_models_dev_sync_result(
        &db,
        crate::services::model_pricing::get_models_dev_sync_state(&db)
            .map_err(|e| e.to_string())?
            .config
            .source,
        true,
        match (result.synced_at, result.error) {
            (Some(synced_at), None) => {
                crate::services::model_pricing::ModelsDevSyncResult::Success {
                    synced_at,
                    entries: Vec::new(),
                }
            }
            (_, Some(error)) => {
                crate::services::model_pricing::ModelsDevSyncResult::Failure { error }
            }
            (None, None) => crate::services::model_pricing::ModelsDevSyncResult::Failure {
                error: "No sync timestamp returned".to_string(),
            },
        },
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

pub fn save_log_config(config_json: &str) -> Result<bool, String> {
    let config: crate::proxy::types::LogConfig =
        serde_json::from_str(config_json).map_err(|e| e.to_string())?;
    let db = Database::init().map_err(|e| e.to_string())?;
    db.set_log_config(&config).map_err(|e| e.to_string())?;
    log::set_max_level(config.to_level_filter());
    Ok(true)
}

pub fn sort_providers(app: AppType, updates_json: &str) -> Result<bool, String> {
    let updates: Vec<ProviderSortUpdate> =
        serde_json::from_str(updates_json).map_err(|e| e.to_string())?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    ProviderService::update_sort_order(&state, app, updates).map_err(|e| e.to_string())
}

pub fn import_providers(app: AppType) -> Result<bool, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    match app {
        AppType::Pi => crate::services::provider::import_pi_providers_from_live(&state)
            .map(|n| n > 0)
            .or_else(live_config_missing_as_false),
        AppType::Omp => crate::services::provider::import_omp_providers_from_live(&state)
            .map(|n| n > 0)
            .or_else(live_config_missing_as_false),
        AppType::OpenCode => crate::services::provider::import_opencode_providers_from_live(&state)
            .map(|count| count > 0)
            .or_else(live_config_missing_as_false),
        AppType::OpenClaw => crate::services::provider::import_openclaw_providers_from_live(&state)
            .map(|count| count > 0)
            .or_else(live_config_missing_as_false),
        AppType::Hermes => crate::services::provider::import_hermes_providers_from_live(&state)
            .map(|count| count > 0)
            .or_else(live_config_missing_as_false),
        AppType::ClaudeDesktop => {
            ProviderService::import_claude_desktop_providers_from_claude(&state)
                .map(|count| count > 0)
                .map_err(|e| e.to_string())
        }
        _ => import_default_config_internal(&state, app).or_else(live_config_missing_as_false),
    }
}

pub fn list_universal_providers() -> Result<IndexMap<String, UniversalProvider>, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    let providers = ProviderService::list_universal(&state).map_err(|e| e.to_string())?;
    let mut value = serde_json::to_value(providers).map_err(|e| e.to_string())?;
    redact_provider_map_secret_values(&mut value, None);
    let providers: std::collections::HashMap<String, UniversalProvider> =
        serde_json::from_value(value).map_err(|e| e.to_string())?;
    Ok(providers.into_iter().collect())
}

pub fn get_universal_provider(id: &str) -> Result<Option<UniversalProvider>, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    let provider = state
        .db
        .get_universal_provider(id)
        .map_err(|e| e.to_string())?;
    let Some(provider) = provider else {
        return Ok(None);
    };
    let mut value = serde_json::to_value(provider).map_err(|e| e.to_string())?;
    redact_secret_values(&mut value);
    serde_json::from_value(value)
        .map(Some)
        .map_err(|e| e.to_string())
}

pub fn upsert_universal_provider(provider_json: &str) -> Result<bool, String> {
    let mut provider: UniversalProvider =
        serde_json::from_str(provider_json).map_err(|e| e.to_string())?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    if let Some(existing_provider) = state
        .db
        .get_universal_provider(&provider.id)
        .map_err(|e| e.to_string())?
    {
        restore_redacted_secret_values_for(&existing_provider, &mut provider)
            .map_err(|e| e.to_string())?;
    }
    ProviderService::upsert_universal(&state, provider).map_err(|e| e.to_string())
}

pub fn delete_universal_provider(id: &str) -> Result<bool, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    ProviderService::delete_universal(&state, id).map_err(|e| e.to_string())
}

pub fn sync_universal_provider(id: &str) -> Result<bool, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    ProviderService::sync_universal_to_apps(&state, id).map_err(|e| e.to_string())
}

pub fn get_routing_global_config() -> Result<crate::proxy::types::GlobalProxyConfig, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime
        .block_on(db.get_global_proxy_config())
        .map_err(|e| e.to_string())
}

pub fn update_routing_global_config(config_json: &str) -> Result<(), String> {
    let config: crate::proxy::types::GlobalProxyConfig =
        serde_json::from_str(config_json).map_err(|e| e.to_string())?;
    #[cfg(feature = "proxy-runtime")]
    {
        let state = routing_state()?;
        routing_runtime()?.block_on(async {
            let external = !state.proxy_service.is_running().await
                && effective_routing_runtime_status(state).await?.running;
            if external {
                // No control channel exists for the detached daemon yet. Never
                // silently change DB addresses while it keeps serving the old one.
                return Err("请先停止外部路由 daemon 再修改全局配置；现有服务和配置未变 (Stop the external routing daemon before changing its configuration)".to_string());
            }
            crate::services::proxy::update_global_proxy_config(state, &config).await
        })
    }
    #[cfg(not(feature = "proxy-runtime"))]
    {
        let state = build_command_state()?;
        crate::runtime::block_on(crate::services::proxy::update_global_proxy_config(
            &state, &config,
        ))
    }
}

pub fn get_routing_app_config(
    app_type: &str,
) -> Result<crate::proxy::types::AppProxyConfig, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime
        .block_on(
            db.get_proxy_config_for_app(&AppType::from_str(app_type).map_err(|e| e.to_string())?),
        )
        .map_err(|e| e.to_string())
}

#[cfg(feature = "proxy-runtime")]
pub fn preflight_routing_app(
    app_type: &str,
) -> Result<crate::proxy::types::AppRoutingPreflight, String> {
    let app = AppType::from_str(app_type).map_err(|e| e.to_string())?;
    let state = build_command_state()?;
    let validation = crate::mode::controller::preflight_enter(&state, &app);
    Ok(crate::proxy::types::AppRoutingPreflight {
        app_type: app.as_str().to_string(),
        can_enable: validation.is_ok(),
        reason: validation.err(),
    })
}

#[cfg(not(feature = "proxy-runtime"))]
pub fn preflight_routing_app(
    app_type: &str,
) -> Result<crate::proxy::types::AppRoutingPreflight, String> {
    Ok(crate::proxy::types::AppRoutingPreflight {
        app_type: app_type.to_string(),
        can_enable: false,
        reason: Some(
            "This helper build does not include remote routing runtime support".to_string(),
        ),
    })
}

// v4 uses provider-level cost multipliers; the old per-app defaults are no
// longer read by the shared billing service. Reject obsolete writes explicitly.
pub fn get_default_cost_multiplier(_app_type: &str) -> Result<String, String> {
    retired_upstream_command("routing-config default-cost-multiplier")
}

pub fn set_default_cost_multiplier(_app_type: &str, _value: &str) -> Result<(), String> {
    retired_upstream_command("routing-config set-default-cost-multiplier")
}

pub fn get_pricing_model_source(app_type: &str) -> Result<String, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime
        .block_on(
            db.get_pricing_model_source(&AppType::from_str(app_type).map_err(|e| e.to_string())?),
        )
        .map_err(|e| e.to_string())
}

pub fn set_pricing_model_source(app_type: &str, value: &str) -> Result<(), String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime
        .block_on(db.set_pricing_model_source(
            &AppType::from_str(app_type).map_err(|e| e.to_string())?,
            value,
        ))
        .map_err(|e| e.to_string())
}

pub fn get_routing_failover_queue(
    app_type: &str,
) -> Result<Vec<crate::database::FailoverQueueItem>, String> {
    crate::services::failover::queue(routing_state()?, app_type)
}

pub fn get_routing_available_failover_providers(app_type: &str) -> Result<Vec<Provider>, String> {
    let app = crate::services::failover::require_failover_app(app_type)?;
    let state = routing_state()?;
    let queue = crate::services::failover::queue(state, app_type)?;
    let mut providers: IndexMap<String, Provider> =
        serde_json::from_value(list_providers(app.clone())?).map_err(|e| e.to_string())?;
    providers.retain(|id, p| {
        !queue.iter().any(|row| &row.provider_id == id)
            && crate::proxy::provider_router::provider_supports_failover(&app, p)
    });
    Ok(providers.into_values().collect())
}

pub fn add_routing_failover_queue(app_type: &str, provider_id: &str) -> Result<(), String> {
    let app = crate::services::failover::require_failover_app(app_type)?;
    let db = &routing_state()?.db;
    crate::services::failover::require_failover_provider(db, &app, provider_id)?;
    db.add_to_failover_queue(&app, provider_id)
        .map_err(|e| e.to_string())
}

pub fn remove_routing_failover_queue(app_type: &str, provider_id: &str) -> Result<(), String> {
    let app = crate::services::failover::require_failover_app(app_type)?;
    routing_runtime()?
        .block_on(
            routing_state()?
                .proxy_service
                .remove_from_failover_queue(&app, provider_id),
        )
        .map_err(|e| e.to_string())
}

pub fn get_routing_auto_failover_enabled(app_type: &str) -> Result<bool, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime
        .block_on(
            db.get_proxy_config_for_app(&AppType::from_str(app_type).map_err(|e| e.to_string())?),
        )
        .map(|config| config.auto_failover_enabled)
        .map_err(|e| e.to_string())
}

pub fn set_routing_auto_failover_enabled(app_type: &str, enabled: bool) -> Result<(), String> {
    routing_runtime()?
        .block_on(crate::services::failover::set_enabled(
            routing_state()?,
            app_type,
            enabled,
        ))
        .map(|_| ())
}

pub fn update_routing_app_config(config_json: &str) -> Result<(), String> {
    let config: crate::proxy::types::AppProxyConfig =
        serde_json::from_str(config_json).map_err(|e| e.to_string())?;

    #[cfg(feature = "proxy-runtime")]
    {
        let state = routing_state()?;
        let db = state.db.clone();
        let runtime = routing_runtime()?;
        runtime.block_on(async {
            let previous = db
                .get_proxy_config_for_app(
                    &AppType::from_str(&config.app_type).map_err(|e| e.to_string())?,
                )
                .await
                .map_err(|e| e.to_string())?;
            let app_type = config.app_type.clone();
            let desired_enabled = config.enabled;
            let app = AppType::from_str(&app_type).map_err(|e| e.to_string())?;

            if desired_enabled {
                crate::mode::controller::preflight_enter(state, &app)?;
            }

            if !desired_enabled {
                if let Err(error) = crate::mode::controller::exit(state, &app).await {
                    let _ = db.update_proxy_config_for_app(previous).await;
                    return Err(error);
                }

                db.update_proxy_config_for_app(config)
                    .await
                    .map_err(|e| e.to_string())?;
                return Ok(());
            }

            // Probe before any write: a malformed daemon response must not
            // leave a new app config behind when the command is rejected.
            let runtime_status = effective_routing_runtime_status(state).await?;
            let external = runtime_status.running && !state.proxy_service.is_running().await;
            db.update_proxy_config_for_app(config)
                .await
                .map_err(|e| e.to_string())?;
            if let Err(error) = crate::mode::controller::enter_with_route_in_runtime(
                state, &app, None, None, external,
            )
            .await
            {
                let _ = db.update_proxy_config_for_app(previous).await;
                return Err(error);
            }

            Ok(())
        })
    }

    #[cfg(not(feature = "proxy-runtime"))]
    {
        if config.enabled {
            return Err(
                "This helper build does not include remote routing runtime support".to_string(),
            );
        }

        let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
        let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
        return runtime
            .block_on(db.update_proxy_config_for_app(config))
            .map_err(|e| e.to_string());
    }
}

pub fn get_routing_provider_health(
    app_type: &str,
    provider_id: &str,
) -> Result<crate::proxy::types::ProviderHealth, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime
        .block_on(db.get_provider_health(
            provider_id,
            &AppType::from_str(app_type).map_err(|e| e.to_string())?,
        ))
        .map_err(|e| e.to_string())
}

pub fn reset_routing_circuit_breaker(app_type: &str, provider_id: &str) -> Result<(), String> {
    let app = AppType::from_str(app_type).map_err(|e| e.to_string())?;
    if !app.spec().local_proxy {
        return Err(format!("{} 不支持本地路由", app.as_str()));
    }
    #[cfg(feature = "proxy-runtime")]
    let state = routing_state()?;
    #[cfg(feature = "proxy-runtime")]
    let db = state.db.clone();
    #[cfg(feature = "proxy-runtime")]
    let runtime = routing_runtime()?;

    #[cfg(not(feature = "proxy-runtime"))]
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    #[cfg(not(feature = "proxy-runtime"))]
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;

    runtime.block_on(async {
        #[cfg(feature = "proxy-runtime")]
        if !state.proxy_service.is_running().await
            && effective_routing_runtime_status(state).await?.running
        {
            return Err("外部路由 daemon 暂不支持重置运行中熔断器；服务及原状态未变 (Live circuit-breaker reset requires a managed runtime)".to_string());
        }
        db.update_provider_health_with_threshold(provider_id, &app, true, None, 1)
            .await
            .map_err(|e| e.to_string())?;

        #[cfg(feature = "proxy-runtime")]
        {
            state
                .proxy_service
                .forget_circuit_breakers(&app, Some(provider_id))
                .await;

            let config = db
                .get_proxy_config_for_app(&AppType::from_str(app_type).map_err(|e| e.to_string())?)
                .await
                .map_err(|e| e.to_string())?;

            if crate::mode::current::is_proxy(&app)
                && config.auto_failover_enabled
                && state.proxy_service.is_running().await
            {
                let current_id = crate::mode::current::provider_for(
                    &db, &app, crate::mode::current::Purpose::InUse,
                ).map_err(|e| e.to_string())?;
                if let Some(current_id) = current_id {
                    let queue = db.get_failover_queue(&AppType::from_str(app_type).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                    let restored_order = queue
                        .iter()
                        .find(|item| item.provider_id == provider_id)
                        .and_then(|item| item.sort_index);
                    let current_order = queue
                        .iter()
                        .find(|item| item.provider_id == current_id)
                        .and_then(|item| item.sort_index);

                    if let (Some(restored), Some(current)) = (restored_order, current_order) {
                        if restored < current {
                            if let Err(error) = crate::mode::controller::record_failover_route(
                                state, &app, provider_id, db.route_revision(&app),
                            ).await
                            {
                                log::error!("[Recovery] 远程熔断器重置后自动切换失败: {error}");
                            }
                        }
                    }
                }
            }
        }

        Ok(())
    })
}

// Older clients used one global setting. Never overwrite individual app policies.
pub fn get_routing_circuit_breaker_config() -> Result<crate::proxy::CircuitBreakerConfig, String> {
    Err("Circuit breaker settings are now per app. Update CC Switch Remote.".into())
}
pub fn update_routing_circuit_breaker_config(_config_json: &str) -> Result<(), String> {
    Err("Circuit breaker settings are now per app. Update CC Switch Remote.".into())
}

pub fn get_routing_circuit_breaker_stats(
    app_type: &str,
    provider_id: &str,
) -> Result<Option<crate::proxy::CircuitBreakerStats>, String> {
    #[cfg(feature = "proxy-runtime")]
    {
        let state = routing_state()?;
        let runtime = routing_runtime()?;
        let app = app_mode_app(app_type)?;
        runtime.block_on(async {
            match state.proxy_service.provider_router().await {
                Some(router) => Ok(router.get_circuit_breaker_stats(provider_id, &app).await),
                None => Ok(None),
            }
        })
    }

    #[cfg(not(feature = "proxy-runtime"))]
    {
        let _ = (app_type, provider_id);
        Ok(None)
    }
}

pub fn get_routing_rectifier_config() -> Result<crate::proxy::types::RectifierConfig, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    db.get_rectifier_config().map_err(|e| e.to_string())
}

pub fn set_routing_rectifier_config(config_json: &str) -> Result<bool, String> {
    let config: crate::proxy::types::RectifierConfig =
        serde_json::from_str(config_json).map_err(|e| e.to_string())?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    db.set_rectifier_config(&config)
        .map_err(|e| e.to_string())?;
    Ok(true)
}

pub fn get_routing_optimizer_config() -> Result<crate::proxy::types::OptimizerConfig, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    db.get_optimizer_config().map_err(|e| e.to_string())
}

pub fn set_routing_optimizer_config(config_json: &str) -> Result<bool, String> {
    let config: crate::proxy::types::OptimizerConfig =
        serde_json::from_str(config_json).map_err(|e| e.to_string())?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    db.set_optimizer_config(&config)
        .map_err(|e| e.to_string())?;
    Ok(true)
}

pub fn get_routing_global_outbound_proxy() -> Result<Option<String>, String> {
    let db = Database::init().map_err(|e| e.to_string())?;
    db.get_global_proxy_url().map_err(|e| e.to_string())
}

pub fn set_routing_global_outbound_proxy(url: &str) -> Result<(), String> {
    let db = Database::init().map_err(|e| e.to_string())?;
    let trimmed = url.trim();
    let url = if trimmed.is_empty() || trimmed == "-" {
        None
    } else {
        Some(trimmed)
    };
    crate::proxy::http_client::validate_proxy(url)?;
    db.set_global_proxy_url(url).map_err(|e| e.to_string())?;
    crate::proxy::http_client::apply_proxy(url)
}

pub fn export_database_sql() -> Result<String, String> {
    let db = Database::init().map_err(|e| e.to_string())?;
    db.export_sql_string().map_err(|e| e.to_string())
}

pub fn import_database_sql_b64(encoded_sql: &str) -> Result<Value, String> {
    let sql_bytes = {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        STANDARD.decode(encoded_sql).map_err(|e| e.to_string())?
    };
    let sql = String::from_utf8(sql_bytes).map_err(|e| e.to_string())?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let backup_id = db.import_sql_string(&sql).map_err(|e| e.to_string())?;
    let sync_warning = run_cli_post_import_sync(db).err();

    let mut payload = json!({
        "success": true,
        "message": "SQL imported successfully",
        "backupId": backup_id
    });
    if let Some(warning) = sync_warning {
        payload["warning"] = Value::String(warning);
    }
    Ok(payload)
}

pub fn preflight_database_sql_b64(
    encoded_sql: &str,
    source: crate::remote_restore_preflight::SourceKind,
) -> Result<crate::remote_restore_preflight::RestorePreflightReport, String> {
    let sql_bytes = {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        STANDARD.decode(encoded_sql).map_err(|e| e.to_string())?
    };
    let sql = String::from_utf8(sql_bytes).map_err(|e| e.to_string())?;
    crate::remote_restore_preflight::preflight_sql(&sql, source).map_err(|e| e.to_string())
}

pub fn import_database_sql_b64_with_mode(
    encoded_sql: &str,
    mode: crate::remote_restore_preflight::RestoreMode,
) -> Result<Value, String> {
    let sql_bytes = {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        STANDARD.decode(encoded_sql).map_err(|e| e.to_string())?
    };
    let sql = String::from_utf8(sql_bytes).map_err(|e| e.to_string())?;
    let sql = match mode {
        crate::remote_restore_preflight::RestoreMode::Exact => sql,
        crate::remote_restore_preflight::RestoreMode::PortableProvider => {
            crate::remote_restore_preflight::transform_sql_for_portable_restore(&sql)
                .map_err(|e| e.to_string())?
        }
    };
    let encoded = {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        STANDARD.encode(sql)
    };
    import_database_sql_b64(&encoded)
}

pub fn create_database_backup() -> Result<String, String> {
    let db = Database::init().map_err(|e| e.to_string())?;
    let path = db
        .backup_database_file()
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Database file not found, backup skipped".to_string())?;
    Ok(path
        .file_name()
        .map(|filename| filename.to_string_lossy().into_owned())
        .unwrap_or_default())
}

pub fn list_database_backups() -> Result<Vec<crate::database::backup::BackupEntry>, String> {
    Database::list_backups().map_err(|e| e.to_string())
}

pub fn restore_database_backup(filename: &str) -> Result<String, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let restored = db
        .restore_from_backup(filename)
        .map_err(|e| e.to_string())?;
    if let Err(error) = run_cli_post_import_sync(db) {
        // Keep the established string-only Helper response stable while
        // recording an incomplete derived-file projection for operators.
        log::warn!("[Restore] post-restore sync warning: {error}");
    }
    Ok(restored)
}

pub fn rename_database_backup(old_filename: &str, new_name: &str) -> Result<String, String> {
    Database::rename_backup(old_filename, new_name).map_err(|e| e.to_string())
}

pub fn delete_database_backup(filename: &str) -> Result<bool, String> {
    Database::delete_backup(filename).map_err(|e| e.to_string())?;
    Ok(true)
}

fn live_config_missing_as_false(error: AppError) -> Result<bool, String> {
    match &error {
        AppError::Localized { key, .. }
            if matches!(
                *key,
                "claude.live.missing"
                    | "codex.live.missing"
                    | "gemini.live.missing"
                    | "opencode.config.missing"
                    | "openclaw.config.missing"
                    | "hermes.config.missing"
            ) =>
        {
            Ok(false)
        }
        _ => Err(error.to_string()),
    }
}

fn import_default_config_internal(state: &AppState, app_type: AppType) -> Result<bool, AppError> {
    let imported = ProviderService::import_default_config(state, app_type.clone())?;

    if imported {
        if state.db.should_auto_extract_config_snippet(&app_type)? {
            match ProviderService::extract_common_config_snippet(state, app_type.clone()) {
                Ok(snippet) if !snippet.is_empty() && snippet != "{}" => {
                    let _ = state.db.set_config_snippet(&app_type, Some(snippet));
                    let _ = state.db.set_config_snippet_cleared(&app_type, false);
                }
                _ => {}
            }
        }

        ProviderService::migrate_legacy_common_config_usage_if_needed(state, app_type)?;
    }

    Ok(imported)
}

pub fn get_openclaw_default_model(
) -> Result<Option<crate::openclaw_config::OpenClawDefaultModel>, String> {
    crate::openclaw_config::get_default_model().map_err(|e| e.to_string())
}

pub fn set_openclaw_default_model(
    model_json: &str,
) -> Result<crate::openclaw_config::OpenClawWriteOutcome, String> {
    let model: crate::openclaw_config::OpenClawDefaultModel =
        serde_json::from_str(model_json).map_err(|e| e.to_string())?;
    crate::openclaw_config::set_default_model(&model).map_err(|e| e.to_string())
}

pub fn get_openclaw_env() -> Result<crate::openclaw_config::OpenClawEnvConfig, String> {
    crate::openclaw_config::get_env_config().map_err(|e| e.to_string())
}

pub fn set_openclaw_env(
    env_json: &str,
) -> Result<crate::openclaw_config::OpenClawWriteOutcome, String> {
    let env: crate::openclaw_config::OpenClawEnvConfig =
        serde_json::from_str(env_json).map_err(|e| e.to_string())?;
    crate::openclaw_config::set_env_config(&env).map_err(|e| e.to_string())
}

pub fn get_openclaw_tools() -> Result<crate::openclaw_config::OpenClawToolsConfig, String> {
    crate::openclaw_config::get_tools_config().map_err(|e| e.to_string())
}

pub fn set_openclaw_tools(
    tools_json: &str,
) -> Result<crate::openclaw_config::OpenClawWriteOutcome, String> {
    let tools: crate::openclaw_config::OpenClawToolsConfig =
        serde_json::from_str(tools_json).map_err(|e| e.to_string())?;
    crate::openclaw_config::set_tools_config(&tools).map_err(|e| e.to_string())
}

pub fn get_openclaw_agents_defaults(
) -> Result<Option<crate::openclaw_config::OpenClawAgentsDefaults>, String> {
    crate::openclaw_config::get_agents_defaults().map_err(|e| e.to_string())
}

pub fn set_openclaw_agents_defaults(
    defaults_json: &str,
) -> Result<crate::openclaw_config::OpenClawWriteOutcome, String> {
    let defaults: crate::openclaw_config::OpenClawAgentsDefaults =
        serde_json::from_str(defaults_json).map_err(|e| e.to_string())?;
    crate::openclaw_config::set_agents_defaults(&defaults).map_err(|e| e.to_string())
}

pub fn scan_openclaw_health() -> Result<Vec<crate::openclaw_config::OpenClawHealthWarning>, String>
{
    crate::openclaw_config::scan_openclaw_config_health().map_err(|e| e.to_string())
}

pub fn list_mcp_servers() -> Result<IndexMap<String, McpServer>, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    McpService::get_all_servers(&state).map_err(|e| e.to_string())
}

pub fn upsert_mcp_server(server_json: &str) -> Result<(), String> {
    let server: McpServer = serde_json::from_str(server_json).map_err(|e| e.to_string())?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    McpService::upsert_server(&state, server).map_err(|e| e.to_string())
}

pub fn delete_mcp_server(id: &str) -> Result<bool, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    McpService::delete_server(&state, id).map_err(|e| e.to_string())
}

pub fn toggle_mcp_app(server_id: &str, app: AppType, enabled: bool) -> Result<(), String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    McpService::toggle_app(&state, server_id, app, enabled).map_err(|e| e.to_string())
}

pub fn import_mcp_from_apps() -> Result<usize, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    McpService::import_from_all_apps(&state).map_err(|e| e.to_string())
}

pub fn list_prompts(app: AppType) -> Result<IndexMap<String, Prompt>, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    PromptService::get_prompts(&state, app).map_err(|e| e.to_string())
}

pub fn upsert_prompt(app: AppType, id: &str, prompt_json: &str) -> Result<(), String> {
    let prompt: Prompt = serde_json::from_str(prompt_json).map_err(|e| e.to_string())?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    PromptService::upsert_prompt(&state, app, id, prompt).map_err(|e| e.to_string())
}

pub fn delete_prompt(app: AppType, id: &str) -> Result<(), String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    PromptService::delete_prompt(&state, app, id).map_err(|e| e.to_string())
}

pub fn enable_prompt(app: AppType, id: &str) -> Result<(), String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    PromptService::enable_prompt(&state, app, id).map_err(|e| e.to_string())
}

pub fn import_prompt_from_file(app: AppType) -> Result<String, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let state = build_remote_app_state(db);
    PromptService::import_from_file(&state, app).map_err(|e| e.to_string())
}

pub fn current_prompt_file_content(app: AppType) -> Result<Option<String>, String> {
    PromptService::get_current_file_content(app).map_err(|e| e.to_string())
}

pub fn list_installed_skills() -> Result<Vec<InstalledSkill>, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    SkillService::get_all_installed(&db).map_err(|e| e.to_string())
}

pub fn list_skill_backups() -> Result<Vec<SkillBackupEntry>, String> {
    SkillService::list_backups().map_err(|e| e.to_string())
}

pub fn delete_skill_backup(backup_id: &str) -> Result<bool, String> {
    SkillService::delete_backup(backup_id).map_err(|e| e.to_string())?;
    Ok(true)
}

pub fn install_skill_unified(
    skill_json: &str,
    current_app: AppType,
) -> Result<InstalledSkill, String> {
    let skill: DiscoverableSkill = serde_json::from_str(skill_json).map_err(|e| e.to_string())?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let service = SkillService::new();
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime
        .block_on(service.install(&db, &skill, &current_app))
        .map_err(|e| e.to_string())
}

pub fn uninstall_skill_unified(id: &str) -> Result<SkillUninstallResult, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    SkillService::uninstall(&db, id).map_err(|e| e.to_string())
}

pub fn restore_skill_backup(
    backup_id: &str,
    current_app: AppType,
) -> Result<InstalledSkill, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    SkillService::restore_from_backup(&db, backup_id, &current_app).map_err(|e| e.to_string())
}

pub fn toggle_skill_app(id: &str, app: AppType, enabled: bool) -> Result<bool, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    SkillService::toggle_app(&db, id, &app, enabled).map_err(|e| e.to_string())?;
    Ok(true)
}

pub fn scan_unmanaged_skills() -> Result<Vec<UnmanagedSkill>, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    SkillService::scan_unmanaged(&db).map_err(|e| e.to_string())
}

pub fn import_skills_from_apps(imports_json: &str) -> Result<Vec<InstalledSkill>, String> {
    let imports: Vec<ImportSkillSelection> =
        serde_json::from_str(imports_json).map_err(|e| e.to_string())?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    SkillService::import_from_apps(&db, imports).map_err(|e| e.to_string())
}

/// 与 desktop 的 `discover_available_skills` 共用同一份报告实现：v4 起返回
/// 「读到的 Skills + 没读到的仓库」，远端必须跟着一起返回，否则前端拿 .skills 会拿到 undefined。
pub fn discover_available_skills() -> Result<SkillDiscoveryResult, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let repos = db.get_skill_repos().map_err(|e| e.to_string())?;
    let service = SkillService::new();
    crate::runtime::block_on(service.discover_available_report(repos, false))
        .map_err(|e| e.to_string())
}

/// 只列出主副本已经不在的 Skill 记录。
pub fn list_missing_skills() -> Result<Vec<String>, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    SkillService::list_missing(&db).map_err(|e| e.to_string())
}

/// 只移除主副本已经不在的 Skill 记录，返回实际移除的 ID。
pub fn remove_missing_skills(ids_json: &str) -> Result<Vec<String>, String> {
    let ids: Vec<String> = serde_json::from_str(ids_json).map_err(|e| e.to_string())?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    SkillService::remove_missing(&db, &ids).map_err(|e| e.to_string())
}

/// 同上：与 desktop 的 `check_skill_updates` 共用 `check_updates_report`。
pub fn check_skill_updates(ids_json: Option<&str>) -> Result<SkillUpdateCheckResult, String> {
    let ids = ids_json
        .map(|raw| serde_json::from_str::<Vec<String>>(raw).map_err(|e| e.to_string()))
        .transpose()?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let service = SkillService::new();
    crate::runtime::block_on(service.check_updates_report(&db, ids.as_deref()))
        .map_err(|e| e.to_string())
}

pub fn update_skill(id: &str) -> Result<InstalledSkill, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    let service = SkillService::new();
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime
        .block_on(service.update_skill(&db, id))
        .map_err(|e| e.to_string())
}

pub fn list_skill_repos() -> Result<Vec<SkillRepo>, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    db.get_skill_repos().map_err(|e| e.to_string())
}

pub fn add_skill_repo(repo_json: &str) -> Result<bool, String> {
    let mut repo: SkillRepo = serde_json::from_str(repo_json).map_err(|e| e.to_string())?;
    repo.host = repo.host.trim().to_ascii_lowercase();
    SkillService::validate_repo(&repo).map_err(|e| e.to_string())?;
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    db.save_skill_repo(&repo).map_err(|e| e.to_string())?;
    Ok(true)
}

pub fn remove_skill_repo(owner: &str, name: &str) -> Result<bool, String> {
    let db = Arc::new(Database::init().map_err(|e| e.to_string())?);
    db.delete_skill_repo(owner, name)
        .map_err(|e| e.to_string())?;
    Ok(true)
}

#[cfg(all(test, feature = "proxy-runtime"))]
mod tests {
    use super::*;
    use serial_test::serial;

    struct TestHomeGuard(Option<std::ffi::OsString>);

    impl TestHomeGuard {
        fn set(path: &std::path::Path) -> Self {
            let previous = std::env::var_os("CC_SWITCH_TEST_HOME");
            std::env::set_var("CC_SWITCH_TEST_HOME", path);
            Self(previous)
        }
    }

    impl Drop for TestHomeGuard {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
                None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
            }
        }
    }

    #[test]
    #[serial]
    fn routing_database_observes_serve_writes_and_preserves_state_on_error() {
        let home = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(home.path());
        let db = open_routing_database().unwrap();
        let read = || db.get_pricing_model_source_sync(&AppType::Claude).unwrap();
        assert_eq!(read(), "response");
        let write = |value: &str| {
            crate::cli::serve::handle_line(
                &json!({
                    "id": "pricing",
                    "command": ["routing-config", "set-pricing-model-source", "claude", value]
                })
                .to_string(),
            )
        };
        assert!(write("request").ok);
        assert_eq!(read(), "request");
        assert!(!write("invalid").ok);
        assert_eq!(read(), "request");
        assert!(write("response").ok);
        assert_eq!(read(), "response");
    }

    #[test]
    #[serial]
    fn helper_skill_repo_uses_shared_validation_before_writing() {
        let home = tempfile::tempdir().unwrap();
        let _guard = TestHomeGuard::set(home.path());
        let repo = json!({"host": " GitHub.COM ", "owner": "fixture", "name": "sample", "branch": "main", "enabled": true});
        add_skill_repo(&repo.to_string()).unwrap();
        let mut invalid = repo.clone();
        invalid["branch"] = json!("../invalid");
        assert!(add_skill_repo(&invalid.to_string()).is_err());
        let repos = list_skill_repos().unwrap();
        let saved = repos.iter().find(|r| r.owner == "fixture").unwrap();
        assert_eq!(saved.host, "github.com");
        assert_eq!(saved.branch, "main");
    }

    #[test]
    #[serial]
    fn helper_settings_save_preserves_redacted_secrets_and_backend_migrations() {
        use crate::settings::{
            AppSettings, CodexProviderTemplateMigration, LocalMigrations, S3SyncSettings,
            WebDavSyncSettings,
        };

        let home = tempfile::tempdir().expect("temporary home");
        let _guard = TestHomeGuard::set(home.path());
        let existing = AppSettings {
            webdav_sync: Some(WebDavSyncSettings {
                base_url: "https://dav.example.com".to_string(),
                username: "alice".to_string(),
                password: "webdav-secret".to_string(),
                encryption_key: "fixture-dav-key".into(),
                ..WebDavSyncSettings::default()
            }),
            s3_sync: Some(S3SyncSettings {
                bucket: "settings-test".to_string(),
                access_key_id: "ak".to_string(),
                secret_access_key: "s3-secret".to_string(),
                encryption_key: "fixture-s3-key".into(),
                ..S3SyncSettings::default()
            }),
            local_migrations: Some(LocalMigrations {
                codex_provider_template_v1: Some(CodexProviderTemplateMigration {
                    completed_at: "2026-08-10T00:00:00Z".to_string(),
                    migrated_provider_ids: vec!["legacy".to_string()],
                }),
                ..LocalMigrations::default()
            }),
            ..AppSettings::default()
        };
        crate::settings::update_settings(existing).expect("seed settings");

        let mut incoming = get_settings();
        assert!(incoming
            .webdav_sync
            .as_ref()
            .unwrap()
            .encryption_key
            .is_empty());
        assert!(incoming.s3_sync.as_ref().unwrap().encryption_key.is_empty());
        incoming.language = Some("zh".to_string());
        incoming.local_migrations = None;
        save_settings(&serde_json::to_string(&incoming).expect("settings JSON"))
            .expect("helper settings save");

        let saved = crate::settings::get_settings();
        assert_eq!(
            saved.webdav_sync.as_ref().unwrap().encryption_key,
            "fixture-dav-key"
        );
        assert_eq!(
            saved.s3_sync.as_ref().unwrap().encryption_key,
            "fixture-s3-key"
        );
        assert_eq!(
            saved
                .webdav_sync
                .as_ref()
                .map(|value| value.password.as_str()),
            Some("webdav-secret")
        );
        assert_eq!(
            saved
                .s3_sync
                .as_ref()
                .map(|value| value.secret_access_key.as_str()),
            Some("s3-secret")
        );
        assert!(saved
            .local_migrations
            .as_ref()
            .and_then(|value| value.codex_provider_template_v1.as_ref())
            .is_some());
        assert_eq!(saved.language.as_deref(), Some("zh"));
    }

    #[test]
    #[serial]
    fn helper_settings_save_reports_pending_migration_without_rolling_back_saved_state() {
        let home = tempfile::tempdir().expect("temporary home");
        let _guard = TestHomeGuard::set(home.path());
        crate::settings::update_settings(crate::settings::AppSettings::default())
            .expect("seed settings");
        let state = build_command_state().expect("isolated helper state");
        let mut incoming = crate::settings::get_settings_for_frontend();
        incoming.language = Some("zh".to_string());
        incoming.unify_codex_session_history = true;
        incoming.unify_codex_migrate_existing = Some(true);

        let result = crate::settings::save_settings_with_state_and_migration_runner(
            &state,
            incoming,
            || {
                Err(crate::error::AppError::Message(
                    "injected migration failure".to_string(),
                ))
            },
        );

        let response = result
            .expect("settings and live state already committed; pending migration is a warning");
        assert!(response.saved);
        assert_eq!(
            response
                .warning
                .as_ref()
                .map(|warning| warning.code.as_str()),
            Some("codex_history_migration_pending")
        );
        assert!(response
            .warning
            .as_ref()
            .is_some_and(|warning| warning.message.contains("injected migration failure")));
        let helper_response = serde_json::to_value(crate::cli::types::ok(response.clone()))
            .expect("serialize helper response");
        assert_eq!(
            helper_response
                .get("ok")
                .and_then(serde_json::Value::as_bool),
            Some(true)
        );
        assert_eq!(
            helper_response
                .pointer("/data/saved")
                .and_then(serde_json::Value::as_bool),
            Some(true)
        );
        assert_eq!(
            helper_response
                .pointer("/data/warning/code")
                .and_then(serde_json::Value::as_str),
            Some("codex_history_migration_pending")
        );
        let saved = crate::settings::get_settings();
        assert_eq!(saved.language.as_deref(), Some("zh"));
        assert!(saved.unify_codex_session_history);
        assert_eq!(saved.unify_codex_migrate_existing, Some(true));
    }

    #[test]
    fn routing_daemon_service_unit_runs_current_helper_binary() {
        let unit = routing_daemon_service_unit("/root/.local/bin/cc-switch-remote-helper");

        assert!(unit.contains("ExecStart=\"/root/.local/bin/cc-switch-remote-helper\" --json routing-runtime daemon-run"));
        assert!(unit.contains("Restart=on-failure"));
        assert!(!unit.contains("npm"));
        assert!(!unit.contains("cargo"));
    }

    #[test]
    #[serial]
    fn helper_restore_projection_writes_enabled_prompt_from_restored_database() {
        let home = tempfile::tempdir().expect("temporary home");
        let _guard = TestHomeGuard::set(home.path());
        let db = Arc::new(Database::init().expect("initialize helper database"));
        let prompt = crate::prompt::Prompt {
            id: "restored-prompt".to_string(),
            name: "Restored prompt".to_string(),
            content: "restored prompt content".to_string(),
            description: None,
            enabled: true,
            created_at: Some(1),
            updated_at: Some(1),
        };
        db.save_prompt(&crate::app_config::AppType::Claude, &prompt)
            .expect("save restored prompt");

        let live_path = home.path().join(".claude/CLAUDE.md");
        std::fs::create_dir_all(live_path.parent().expect("prompt directory"))
            .expect("create prompt directory");
        std::fs::write(&live_path, "unmanaged local prompt").expect("seed live prompt");

        run_cli_post_import_sync(db).expect("project restored helper state");

        assert_eq!(
            std::fs::read_to_string(&live_path).expect("read projected prompt"),
            "restored prompt content"
        );
    }

    #[test]
    #[serial]
    fn helper_restore_projection_keeps_unmanaged_prompt_when_snapshot_enables_none() {
        let home = tempfile::tempdir().expect("temporary home");
        let _guard = TestHomeGuard::set(home.path());
        let db = Arc::new(Database::init().expect("initialize helper database"));
        let prompt = crate::prompt::Prompt {
            id: "disabled-restored-prompt".to_string(),
            name: "Disabled restored prompt".to_string(),
            content: "snapshot prompt that is disabled".to_string(),
            description: None,
            enabled: false,
            created_at: Some(1),
            updated_at: Some(1),
        };
        db.save_prompt(&crate::app_config::AppType::Claude, &prompt)
            .expect("save restored prompt");

        let live_path = home.path().join(".claude/CLAUDE.md");
        std::fs::create_dir_all(live_path.parent().expect("prompt directory"))
            .expect("create prompt directory");
        let unmanaged = "unmanaged local prompt\nwith exact bytes";
        std::fs::write(&live_path, unmanaged).expect("seed live prompt");

        run_cli_post_import_sync(db).expect("project restored helper state");

        assert_eq!(
            std::fs::read_to_string(&live_path).expect("read preserved prompt"),
            unmanaged
        );
    }

    #[test]
    fn routing_status_probe_url_uses_connectable_loopback_host() {
        assert_eq!(
            routing_status_probe_url("0.0.0.0", 15721),
            "http://127.0.0.1:15721/status"
        );
        assert_eq!(
            routing_status_probe_url("::", 15721),
            "http://[::1]:15721/status"
        );
        assert_eq!(
            routing_status_probe_url("192.168.1.10", 15721),
            "http://192.168.1.10:15721/status"
        );
    }
}

/// Remote-adapted native provider state. The same service supplies the local Pi/OMP UI.
pub fn pi_current_state(app: AppType) -> Result<crate::services::pi_state::PiCurrentState, String> {
    if !matches!(app, AppType::Pi | AppType::Omp) {
        return Err("Only Pi and Oh My Pi support this command".into());
    }
    crate::services::pi_state::PiStateService::current_for_app(&build_command_state()?, &app)
        .map_err(|e| e.to_string())
}

pub fn update_pi_provider_usage_script(app: AppType, id: &str, json: &str) -> Result<bool, String> {
    if !matches!(app, AppType::Pi | AppType::Omp) {
        return Err("Only Pi and Oh My Pi support this command".into());
    }
    let mut incoming: crate::provider::UsageScript =
        serde_json::from_str(json).map_err(|e| e.to_string())?;
    let state = build_command_state()?;
    // Script credentials follow the centralized read/redact/restore contract.
    if let Some(row) = state
        .db
        .get_provider_by_id(id, &app)
        .map_err(|e| e.to_string())?
    {
        if let Some(existing) = row.meta.and_then(|m| m.usage_script) {
            let base = serde_json::to_value(existing).map_err(|e| e.to_string())?;
            let mut draft = serde_json::to_value(incoming).map_err(|e| e.to_string())?;
            restore_redacted_secret_values_for(&base, &mut draft).map_err(|e| e.to_string())?;
            incoming = serde_json::from_value(draft).map_err(|e| e.to_string())?;
        }
    }
    ProviderService::update_pi_usage_script(&state, app, id, incoming).map_err(|e| e.to_string())
}

pub fn usage_first_date(params_json: &str) -> Result<Option<String>, String> {
    let params = parse_usage_params(params_json)?;
    let db = Database::init().map_err(|e| e.to_string())?;
    db.get_first_usage_date(
        params.app_type.as_deref(),
        params.provider_name.as_deref(),
        params.model.as_deref(),
    )
    .map_err(|e| e.to_string())
}

pub fn opencode_default_model() -> Result<Option<String>, String> {
    crate::opencode_config::get_default_model().map_err(|e| e.to_string())
}

pub fn set_opencode_default_model(model: &str) -> Result<(), String> {
    crate::opencode_config::set_default_model(model).map_err(|e| e.to_string())
}
