//! 故障转移队列命令
//!
//! 管理代理模式下的故障转移队列（基于 providers 表的 in_failover_queue 字段）

use crate::app_config::AppType;
use crate::database::FailoverQueueItem;
use crate::provider::Provider;
use crate::store::AppState;
use std::str::FromStr;
use tauri::Emitter;

use crate::services::failover::{require_failover_app, require_failover_provider};
#[cfg(test)]
mod tests {
    use super::{require_failover_app, require_failover_provider};
    use crate::app_config::AppType;
    use crate::database::Database;
    use crate::provider::{AuthBinding, AuthBindingSource, Provider, ProviderMeta};
    use serde_json::json;

    #[test]
    fn failover_rejects_apps_without_a_proxy_data_plane() {
        assert!(require_failover_app("claude").is_ok());
        assert!(require_failover_app("agy").is_ok());
        assert!(require_failover_app("claude-desktop").is_err());
        assert!(require_failover_app("pi").is_err());
    }

    #[test]
    fn failover_rejects_codex_official_account_cards() {
        let db = Database::memory().expect("memory db");
        let mut official = Provider::with_id(
            "official-a".to_string(),
            "OpenAI Official".to_string(),
            json!({ "auth": {}, "config": "" }),
            None,
        );
        official.category = Some("official".to_string());
        official.meta = Some(ProviderMeta {
            auth_binding: Some(AuthBinding {
                source: AuthBindingSource::ManagedAccount,
                auth_provider: Some("codex_oauth".to_string()),
                account_id: Some("account-a".to_string()),
            }),
            ..Default::default()
        });
        db.save_provider(&AppType::Codex, &official)
            .expect("save official");

        assert!(require_failover_provider(&db, &AppType::Codex, &official.id).is_err());
    }

    /// agy：只能直连的卡、和路由那家协议不同的卡都进不了队列。
    #[test]
    #[serial_test::serial]
    fn failover_rejects_agy_direct_only_and_other_protocol_cards() {
        let _home = crate::test_support::TempUserHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let db = Database::memory().expect("memory db");
        let card = |id: &str, settings: serde_json::Value| {
            Provider::with_id(id.to_string(), id.to_string(), settings, None)
        };
        let mut official = card("google", json!({"env": {}}));
        official.category = Some("official".to_string());
        let cards = [
            official,
            card(
                "keyless",
                json!({"env": {"GOOGLE_GEMINI_BASE_URL": "https://k.test"}}),
            ),
            card(
                "ca",
                json!({"env": {"GEMINI_API_KEY": "k"}, "gateway": {"caCertPath": "/etc/ca.pem"}}),
            ),
            card(
                "deepseek",
                json!({"env": {"GEMINI_API_KEY": "k",
                    "GOOGLE_GEMINI_BASE_URL": "https://api.deepseek.com/v1"},
                    "gateway": {"wireProtocol": "openai"}}),
            ),
            card("rc", json!({"env": {"GEMINI_API_KEY": "k"}})),
            card("packy", json!({"env": {"GEMINI_API_KEY": "k"}})),
        ];
        for card in &cards {
            db.save_provider(&AppType::Agy, card).expect("save card");
        }
        db.set_current_provider(&AppType::Agy, "packy")
            .expect("set current");

        for id in ["google", "keyless", "ca", "deepseek"] {
            assert!(
                require_failover_provider(&db, &AppType::Agy, id).is_err(),
                "{id}"
            );
        }
        let deepseek = db
            .get_provider_by_id("deepseek", &AppType::Agy)
            .expect("read card")
            .expect("card exists");
        assert!(crate::services::provider::agy_direct::can_route(&deepseek));
        assert!(require_failover_provider(&db, &AppType::Agy, "rc").is_ok());
        // 路由那家自己（开故障转移时队列为空会自动加进来）
        assert!(require_failover_provider(&db, &AppType::Agy, "packy").is_ok());
        // 路由是 openai 那家时，genai 的卡反过来进不去
        db.set_current_provider(&AppType::Agy, "deepseek")
            .expect("set current");
        assert!(require_failover_provider(&db, &AppType::Agy, "deepseek").is_ok());
        assert!(require_failover_provider(&db, &AppType::Agy, "rc").is_err());
    }
}

#[tauri::command]
pub async fn get_failover_queue(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<Vec<FailoverQueueItem>, String> {
    crate::services::failover::queue(&state, &app_type)
}

/// 添加供应商到故障转移队列。托盘的故障转移子菜单只列队列成员：队列一变就重建。
#[tauri::command]
pub async fn add_to_failover_queue(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    app_type: String,
    provider_id: String,
) -> Result<(), String> {
    let app_enum = require_failover_app(&app_type)?;
    require_failover_provider(&state.db, &app_enum, &provider_id)?;
    state.db.add_to_failover_queue(&app_enum, &provider_id)?;
    crate::tray::refresh_tray_menu(&app);
    Ok(())
}

/// 从故障转移队列移除供应商
#[tauri::command]
pub async fn remove_from_failover_queue(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    app_type: String,
    provider_id: String,
) -> Result<(), String> {
    let app_enum = require_failover_app(&app_type)?;
    state
        .proxy_service
        .remove_from_failover_queue(&app_enum, &provider_id)
        .await?;
    crate::tray::refresh_tray_menu(&app);
    Ok(())
}

/// 获取指定应用的自动故障转移开关状态（从 proxy_config 表读取）
#[tauri::command]
pub async fn get_auto_failover_enabled(
    state: tauri::State<'_, AppState>,
    app_type: String,
) -> Result<bool, String> {
    let app_enum = require_failover_app(&app_type)?;
    Ok(state
        .db
        .get_proxy_config_for_app(&app_enum)
        .await?
        .auto_failover_enabled)
}

/// 设置指定应用的自动故障转移开关状态（写入 proxy_config 表）
///
/// 注意：关闭故障转移时不会清除队列，队列内容会保留供下次开启时使用
#[tauri::command]
pub async fn set_auto_failover_enabled(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    app_type: String,
    enabled: bool,
) -> Result<(), String> {
    let p1_provider_id = crate::services::failover::set_enabled(&state, &app_type, enabled).await?;
    if enabled {
        // 发射 provider-switched 事件（让前端刷新当前供应商）
        let event_data = serde_json::json!({
            "appType": app_type,
            "providerId": p1_provider_id,
            "source": "failoverEnabled"
        });
        let _ = app.emit("provider-switched", event_data);
    }

    // 刷新托盘，确保状态同步（Linux 重建原生菜单，其它平台通知托盘面板，不挂原生菜单）
    crate::tray::refresh_tray_menu(&app);

    Ok(())
}
