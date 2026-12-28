use crate::{provider_kind::ProviderKind, AppType, Provider};
pub(crate) fn map_locale_to_tray_language(locale: &str) -> &'static str {
    let locale = locale.to_lowercase();
    if locale == "zh" {
        "zh"
    } else if locale == "zh-tw"
        || locale.starts_with("zh-tw-")
        || locale == "zh-hk"
        || locale.starts_with("zh-hk-")
        || locale == "zh-mo"
        || locale.starts_with("zh-mo-")
        || locale == "zh-hant"
        || locale.starts_with("zh-hant-")
    {
        "zh-TW"
    } else if locale == "zh" || locale.starts_with("zh-") {
        "zh"
    } else if locale == "ja" || locale.starts_with("ja-") {
        "ja"
    } else if locale == "ko" || locale.starts_with("ko-") {
        "ko"
    } else if locale == "tr" || locale.starts_with("tr-") {
        "tr"
    } else if locale == "ru" || locale.starts_with("ru-") {
        "ru"
    } else if locale == "de" || locale.starts_with("de-") {
        "de"
    } else if locale.is_empty() {
        "zh"
    } else {
        "en"
    }
}
pub(crate) fn detect_system_tray_language() -> &'static str {
    sys_locale::get_locale()
        .as_deref()
        .map(map_locale_to_tray_language)
        .unwrap_or("zh")
}
pub(crate) fn tray_language() -> String {
    crate::settings::get_settings()
        .language
        .unwrap_or_else(|| detect_system_tray_language().to_string())
}
pub(crate) fn is_official_account(app: &AppType, provider: &Provider) -> bool {
    provider.has_official_category()
        || (*app == AppType::Codex && crate::proxy::providers::is_codex_official_provider(provider))
}
pub(crate) fn codex_wire_api(config_text: &str) -> Option<String> {
    if let Ok(doc) = config_text.parse::<toml::Value>() {
        return crate::codex_config::active_provider_str(&doc, "wire_api").map(str::to_string);
    }
    let mut found = config_text.lines().filter_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == "wire_api").then(|| {
            value
                .trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .to_string()
        })
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}
pub(crate) fn provider_needs_routing(app: &AppType, provider: &Provider) -> bool {
    if is_official_account(app, provider) {
        return false;
    }
    let meta = provider.meta.as_ref();
    let managed_oauth = ProviderKind::declared(provider).is_some();
    let full_url = meta.and_then(|meta| meta.is_full_url) == Some(true);
    let api_format = meta
        .and_then(|meta| meta.api_format.as_deref())
        .filter(|fmt| !fmt.is_empty());
    match app {
        AppType::ClaudeDesktop => {
            managed_oauth
                || meta
                    .and_then(|meta| meta.claude_desktop_mode.as_ref())
                    .is_some_and(|mode| *mode == crate::provider::ClaudeDesktopMode::Proxy)
        }
        AppType::Claude => {
            managed_oauth || full_url || api_format.is_some_and(|f| f != "anthropic")
        }
        AppType::Codex | AppType::GrokBuild => {
            managed_oauth
                || full_url
                || matches!(
                    api_format,
                    Some("openai_chat" | "anthropic" | "gemini_native")
                )
                || provider
                    .settings_config
                    .get("config")
                    .and_then(|config| config.as_str())
                    .and_then(codex_wire_api)
                    .is_some_and(|wire_api| {
                        crate::codex_config::is_chat_wire_api(&wire_api)
                            || crate::codex_config::is_anthropic_wire_api(&wire_api)
                            || crate::codex_config::is_gemini_native_wire_api(&wire_api)
                    })
        }
        _ => false,
    }
}
