use crate::init_status::{InitErrorPayload, SkillsMigrationPayload};
pub(crate) use crate::tool_environment::*;
use std::collections::HashMap;
use tauri::AppHandle;

/// 打开外部链接
/// 外部链接白名单：只允许 `http:` / `https:` / `mailto:`。
/// 不带协议的裸域名（如 `example.com/docs`）按旧行为补 `https://`；
/// `javascript:`、`file:`、`data:` 及其他自定义协议一律拒绝（前端已过滤，这里是第二道）。
fn validate_external_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    let parsed = match url::Url::parse(raw) {
        Ok(parsed) => parsed,
        Err(url::ParseError::RelativeUrlWithoutBase) => {
            url::Url::parse(&format!("https://{raw}")).map_err(|_| "链接格式无效".to_string())?
        }
        Err(_) => return Err("链接格式无效".to_string()),
    };
    match parsed.scheme() {
        "http" | "https" if parsed.host_str().is_some_and(|h| !h.is_empty()) => Ok(parsed.into()),
        "mailto" => Ok(parsed.into()),
        "http" | "https" => Err("链接格式无效".to_string()),
        _ => Err("只能打开 http、https 或 mailto 链接".to_string()),
    }
}

#[tauri::command]
pub async fn open_external(app: AppHandle, url: String) -> Result<bool, String> {
    let url = validate_external_url(&url)?;

    crate::host_open::open_url(&app, &url).map_err(|e| format!("打开链接失败: {e}"))?;

    Ok(true)
}

#[tauri::command]
pub async fn copy_text_to_clipboard(text: String) -> Result<bool, String> {
    // Use spawn_blocking to avoid blocking the async runtime
    // Clipboard access can block on some platforms and may have thread/loop constraints
    tokio::task::spawn_blocking(move || {
        let mut clipboard =
            arboard::Clipboard::new().map_err(|e| format!("访问系统剪贴板失败: {e}"))?;
        clipboard
            .set_text(text)
            .map_err(|e| format!("写入系统剪贴板失败: {e}"))?;
        Ok(true)
    })
    .await
    .map_err(|e| format!("剪贴板任务执行失败: {e}"))?
}

#[tauri::command]
pub async fn check_for_updates(handle: AppHandle) -> Result<bool, String> {
    crate::host_open::open_url(
        &handle,
        "https://github.com/PowerDi/cc-switch-remote/releases/latest",
    )
    .map_err(|e| format!("打开更新页面失败: {e}"))?;

    Ok(true)
}

/// The release workflow names the Windows portable archive after the public tag.
fn portable_zip_url(version: &str, arm64: bool) -> Option<String> {
    if arm64 {
        return None;
    }
    let (base, revision) = version
        .trim()
        .strip_prefix('v')
        .unwrap_or(version.trim())
        .split_once("-remote.")?;
    let mut parts = base.split('.');
    let (major, minor, patch, rev) = (
        parts.next()?.parse::<u32>().ok()?,
        parts.next()?.parse::<u32>().ok()?,
        parts.next()?.parse::<u32>().ok()?,
        revision.parse::<u32>().ok()?,
    );
    if parts.next().is_some() || rev == 0 {
        return None;
    }
    let tag = format!("remote-v{major}.{minor}.{patch}-r{rev}");
    Some(format!("https://github.com/PowerDi/cc-switch-remote/releases/download/{tag}/CC-Switch-Remote-{tag}-Windows-Portable.zip"))
}

#[cfg(test)]
#[test]
fn portable_download_matches_remote_workflow() {
    assert_eq!(portable_zip_url("4.0.63-remote.1",false).as_deref(),Some("https://github.com/PowerDi/cc-switch-remote/releases/download/remote-v4.0.63-r1/CC-Switch-Remote-remote-v4.0.63-r1-Windows-Portable.zip"));
    assert!(portable_zip_url("4.0.63", false).is_none());
    assert!(portable_zip_url("4.0.63-remote.1", true).is_none());
}

#[tauri::command]
pub async fn open_portable_update_download(
    handle: AppHandle,
    version: String,
) -> Result<bool, String> {
    let url = portable_zip_url(&version, cfg!(target_arch = "aarch64")).unwrap_or_else(|| {
        "https://github.com/PowerDi/cc-switch-remote/releases/latest".to_string()
    });
    crate::host_open::open_url(&handle, &url).map_err(|e| format!("打开更新页面失败: {e}"))?;

    Ok(true)
}

/// 判断是否为便携版（绿色版）运行
#[tauri::command]
pub async fn is_portable_mode() -> Result<bool, String> {
    Ok(crate::app_update::is_portable())
}

/// 获取应用启动阶段的初始化错误（若有）。
/// 用于前端在早期主动拉取，避免事件订阅竞态导致的提示缺失。
#[tauri::command]
pub async fn get_init_error() -> Result<Option<InitErrorPayload>, String> {
    Ok(crate::init_status::get_init_error())
}

/// 获取 JSON→SQLite 迁移结果（若有）。
/// 只返回一次 true，之后返回 false，用于前端显示一次性 Toast 通知。
#[tauri::command]
pub async fn get_migration_result() -> Result<bool, String> {
    Ok(crate::init_status::take_migration_success())
}

/// 获取 Skills 自动导入（SSOT）迁移结果（若有）。
/// 只返回一次 Some({count})，之后返回 None，用于前端显示一次性 Toast 通知。
#[tauri::command]
pub async fn get_skills_migration_result() -> Result<Option<SkillsMigrationPayload>, String> {
    Ok(crate::init_status::take_skills_migration_result())
}

#[tauri::command]
pub async fn get_tool_versions(
    tools: Option<Vec<String>>,
    wsl_shell_by_tool: Option<HashMap<String, WslShellPreferenceInput>>,
) -> Result<Vec<ToolVersion>, String> {
    crate::tool_environment::get_tool_versions(tools, wsl_shell_by_tool).await
}

#[tauri::command]
pub async fn prepare_tool_uninstall(
    tool: String,
    wsl_shell_by_tool: Option<HashMap<String, WslShellPreferenceInput>>,
) -> Result<Vec<ToolUninstallCandidate>, String> {
    crate::tool_environment::prepare_tool_uninstall(tool, wsl_shell_by_tool).await
}

#[tauri::command]
pub async fn get_tool_installation_updates(
    tool: String,
    path: Option<std::path::PathBuf>,
    include_latest: Option<bool>,
) -> Result<Vec<ToolInstallationUpdate>, String> {
    crate::tool_environment::get_tool_installation_updates(tool, path, include_latest).await
}

#[tauri::command]
pub async fn get_install_manager_availability(
    methods: Vec<InstallMethod>,
) -> Result<HashMap<String, bool>, String> {
    crate::tool_environment::get_install_manager_availability(methods).await
}

// Keep named IPC arguments compatible with existing desktop clients.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn run_tool_lifecycle_action(
    app: AppHandle,
    tools: Vec<String>,
    action: String,
    wsl_shell_by_tool: Option<HashMap<String, WslShellPreferenceInput>>,
    uninstall_plan: Option<ToolUninstallPlan>,
    update_plan: Option<ToolUpdatePlan>,
    confirmed_update: Option<String>,
    install_method: Option<InstallMethod>,
) -> Result<(), String> {
    crate::tool_environment::run_tool_lifecycle_action(
        ToolLifecycleProgress::from_app(app, &normalize_requested_tools(&tools)),
        tools,
        action,
        wsl_shell_by_tool,
        uninstall_plan,
        update_plan,
        confirmed_update,
        install_method,
    )
    .await
}

#[tauri::command]
pub async fn probe_tool_installations(
    tools: Vec<String>,
    native_only: Option<bool>,
    install_method: Option<InstallMethod>,
    include_latest: Option<bool>,
) -> Result<Vec<ToolInstallationReport>, String> {
    crate::tool_environment::probe_tool_installations(
        tools,
        native_only,
        install_method,
        include_latest,
    )
    .await
}

#[tauri::command]
pub async fn list_tool_installations(
    tools: Vec<String>,
) -> Result<Vec<ToolInstallationOverview>, String> {
    crate::tool_environment::list_tool_installations(tools).await
}

#[tauri::command]
pub async fn get_tool_installation_reports(
    tools: Vec<String>,
) -> Result<Vec<ToolInstallationReport>, String> {
    crate::tool_environment::get_tool_installation_reports(tools).await
}

#[tauri::command]
pub async fn get_preferred_tool_installation(
    tool: String,
) -> Result<PreferredToolInstallation, String> {
    crate::tool_environment::get_preferred_tool_installation(tool).await
}

#[tauri::command]
pub async fn set_preferred_tool_installation(
    tool: String,
    path: Option<String>,
    enabled: Option<bool>,
) -> Result<PreferredToolInstallation, String> {
    crate::tool_environment::set_preferred_tool_installation(tool, path, enabled).await
}

#[tauri::command]
pub async fn get_official_claude_desktop_installation() -> Option<OfficialDesktopInstallation> {
    crate::tool_environment::get_official_claude_desktop_installation().await
}

#[tauri::command]
pub async fn get_official_workbuddy_installation(
    edition: crate::workbuddy_config::WorkBuddyEdition,
) -> Option<OfficialDesktopInstallation> {
    crate::tool_environment::get_official_workbuddy_installation(edition).await
}

/// theme: "dark" | "light" | "system"
#[tauri::command]
pub async fn set_window_theme(window: tauri::Window, theme: String) -> Result<(), String> {
    use tauri::Theme;

    let tauri_theme = match theme.as_str() {
        "dark" => Some(Theme::Dark),
        "light" => Some(Theme::Light),
        _ => None, // system default
    };

    window.set_theme(tauri_theme).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn external_url_whitelist() {
        assert_eq!(
            validate_external_url("https://example.com/a").unwrap(),
            "https://example.com/a"
        );
        assert!(validate_external_url("http://localhost:3000").is_ok());
        assert!(validate_external_url("mailto:a@example.com").is_ok());
        assert_eq!(
            validate_external_url("example.com/docs").unwrap(),
            "https://example.com/docs"
        );
        for bad in [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            " javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,<script>alert(1)</script>",
            "vscode://open",
            "https://",
            "",
        ] {
            assert!(validate_external_url(bad).is_err(), "{bad}");
        }
    }
}
