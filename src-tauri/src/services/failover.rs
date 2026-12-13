use crate::{
    app_config::AppType, database::FailoverQueueItem, provider::Provider, store::AppState,
};
use std::str::FromStr;
pub(crate) fn require_failover_app(app_type: &str) -> Result<AppType, String> {
    let app = AppType::from_str(app_type).map_err(|error| format!("无效的应用类型: {error}"))?;
    if !app.spec().local_proxy {
        return Err(format!("{app} 不支持故障转移"));
    }
    Ok(app)
}

pub(crate) fn require_failover_provider(
    db: &crate::database::Database,
    app_type: &AppType,
    provider_id: &str,
) -> Result<Provider, String> {
    let provider = db
        .get_provider_by_id(provider_id, app_type)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("供应商不存在: {provider_id}"))?;
    if !crate::proxy::provider_router::provider_supports_failover(app_type, &provider) {
        return Err(match app_type {
            AppType::Agy => {
                "这张卡只能直连（官方订阅、没填 Key 或用了自定义 CA 证书），不能加入故障转移队列"
                    .to_string()
            }
            _ => "Codex Official 账号卡不支持自动故障转移".to_string(),
        });
    }
    // Antigravity 的队列只收和路由那家同协议的卡（选家时也会跳过，防止之后换了路由留下的）。
    if *app_type == AppType::Agy {
        let route =
            crate::mode::current::provider_for(db, app_type, crate::mode::current::Purpose::InUse)
                .map_err(|error| error.to_string())?
                .filter(|id| id != provider_id)
                .and_then(|id| db.get_provider_by_id(&id, app_type).ok().flatten())
                .filter(crate::services::provider::agy_direct::can_route);
        if route.is_some_and(|route| {
            !crate::proxy::provider_router::same_wire_protocol(app_type, &route, &provider)
        }) {
            return Err(
                "这张卡的协议和路由那家不同：Antigravity 一个网关只能用一种协议，不能加入故障转移队列"
                    .to_string(),
            );
        }
    }
    Ok(provider)
}

pub(crate) fn queue(state: &AppState, app_type: &str) -> Result<Vec<FailoverQueueItem>, String> {
    let app_enum = require_failover_app(&app_type)?;
    let queue = state.db.get_failover_queue(&app_enum)?;
    if !matches!(app_enum, AppType::Codex | AppType::Agy) {
        return Ok(queue);
    }
    let providers = state
        .db
        .get_provider_rows(&app_enum)?
        .into_readable("故障转移队列");
    Ok(queue
        .into_iter()
        .filter(|item| {
            providers.get(&item.provider_id).is_some_and(|provider| {
                crate::proxy::provider_router::provider_supports_failover(&app_enum, provider)
            })
        })
        .collect())
}
pub(crate) async fn set_enabled(
    state: &AppState,
    app_type: &str,
    enabled: bool,
) -> Result<String, String> {
    let app_enum = require_failover_app(app_type)?;
    log::info!(
        "[Failover] Setting auto_failover_enabled: app_type='{app_type}', enabled={enabled}"
    );
    let guard = crate::mode::controller::lock_settled(state, &app_enum)
        .await
        .map_err(|e| e.to_string())?;

    // 读取当前配置
    let mut config = state.db.get_proxy_config_for_app(&app_enum).await?;

    if enabled && !crate::mode::current::is_proxy(&app_enum) {
        return Err("需要先让该应用进入路由模式，再开启故障转移".to_string());
    }

    // 队列为空时把当前供应商自动加入作为 P1，避免用户陷入"必须先加队列才能开启"的死锁
    let mut auto_added_provider_id: Option<String> = None;
    let p1_provider_id = if enabled {
        let all_providers = state
            .db
            .get_provider_rows(&app_enum)?
            .into_readable("开启故障转移");
        let mut queue = state
            .db
            .get_failover_queue(&app_enum)?
            .into_iter()
            .filter(|item| {
                all_providers
                    .get(&item.provider_id)
                    .is_some_and(|provider| {
                        crate::proxy::provider_router::provider_supports_failover(
                            &app_enum, provider,
                        )
                    })
            })
            .collect::<Vec<_>>();

        if queue.is_empty() {
            let current_id = crate::mode::current::provider_for(
                &state.db,
                &app_enum,
                crate::mode::current::Purpose::InUse,
            )?;

            let Some(current_id) = current_id else {
                return Err("故障转移队列为空，且未设置当前供应商，无法开启故障转移".to_string());
            };

            require_failover_provider(&state.db, &app_enum, &current_id)?;

            state.db.add_to_failover_queue(&app_enum, &current_id)?;
            auto_added_provider_id = Some(current_id);

            queue = state
                .db
                .get_failover_queue(&app_enum)?
                .into_iter()
                .filter(|item| {
                    all_providers
                        .get(&item.provider_id)
                        .is_some_and(|provider| {
                            crate::proxy::provider_router::provider_supports_failover(
                                &app_enum, provider,
                            )
                        })
                })
                .collect();
        }

        queue
            .first()
            .map(|item| item.provider_id.clone())
            .ok_or_else(|| "故障转移队列为空，无法开启故障转移".to_string())?
    } else {
        String::new()
    };

    // 开启前先切到 P1。只有切换成功后才写入 auto_failover_enabled=true，
    // 避免 P1 不可切换（例如 official provider）时留下“开关已开但目标未切”的脏状态。
    // Stack 模式不做故障转移，切换在锁内拒绝。
    if enabled {
        if let Err(e) = crate::mode::controller::switch_route_for_failover_locked(
            state,
            &app_enum,
            &p1_provider_id,
        )
        .await
        {
            if let Some(provider_id) = auto_added_provider_id {
                let _ = state
                    .proxy_service
                    .remove_from_failover_queue(&app_enum, &provider_id)
                    .await;
            }
            return Err(e);
        }
    }

    // 更新 auto_failover_enabled 字段（enabled 是模式的镜像，保持和模式一致）
    config.auto_failover_enabled = enabled;
    config.enabled = crate::mode::current::is_proxy(&app_enum);

    // 写回数据库
    state.db.update_proxy_config_for_app(config).await?;
    drop(guard);

    Ok(p1_provider_id)
}
