pub mod commands;
pub mod serve;
pub mod types;

use serde_json::Value;

pub enum CliRunResult {
    Json(Value),
    Served,
}

pub fn run(args: &[String]) -> Value {
    match run_entry(args) {
        CliRunResult::Json(value) => value,
        CliRunResult::Served => serde_json::to_value(types::ok(())).expect("serialize serve end"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[serial_test::serial]
    fn provider_config_v4_roundtrip() {
        use crate::test_support::{EnvVars, TestHome};
        use serde_json::json;
        let home = TestHome::new();
        let root = home.path();
        let _env = EnvVars::new()
            .set("LOCALAPPDATA", root)
            .set("XDG_CONFIG_HOME", root)
            .remove("KIMI_CODE_HOME")
            .remove("COPILOT_HOME")
            .remove("COPILOT_PROVIDERS_CONFIG")
            .remove("DSH_HOME")
            .remove("CODEBUDDY_CONFIG_DIR")
            .remove("WORKBUDDY_CONFIG_DIR")
            .remove("WORKBUDDY_AI_CONFIG_DIR")
            .remove("QODER_CONFIG_DIR")
            .remove("QODERCN_CONFIG_DIR");
        let call =
            |args: &[&str]| run_command(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(call(&["status"])["data"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("provider-config-v4")));
        let url = "https://old.example.test/v1";
        let secret = "fixture-private-key";
        let cases = [
            (
                "kimi",
                json!({"provider":{"type":"openai","base_url":url,"api_key":secret},"models":{"demo":{"model":"demo","max_context_size":8192}}}),
                "/provider/base_url",
            ),
            (
                "agy",
                json!({"env":{"GOOGLE_GEMINI_BASE_URL":url,"GEMINI_API_KEY":secret}}),
                "/env/GOOGLE_GEMINI_BASE_URL",
            ),
            (
                "claude-desktop",
                json!({"env":{"ANTHROPIC_BASE_URL":url,"ANTHROPIC_AUTH_TOKEN":secret}}),
                "/env/ANTHROPIC_BASE_URL",
            ),
            (
                "copilot",
                json!({"provider":{"baseUrl":url,"apiKey":secret,"type":"openai","wireApi":"completions"},"models":[{"id":"demo","maxContextWindowTokens":8192,"maxOutputTokens":2048}]}),
                "/provider/baseUrl",
            ),
            (
                "workbuddy",
                json!({"vendor":"Demo","apiKey":secret,"url":url,"models":[{"id":"demo","name":"Demo"}]}),
                "/url",
            ),
            (
                "codebuddy",
                json!({"url":url,"apiKey":secret,"name":"Demo"}),
                "/url",
            ),
            (
                "zcode",
                json!({"kind":"openai","options":{"baseURL":url,"apiKey":secret},"models":{"demo":{}}}),
                "/options/baseURL",
            ),
            (
                "qoder",
                json!({"protocol":"openai-responses","baseUrl":url,"apiKey":secret,"model":"demo","models":[{"model":"demo"}]}),
                "/baseUrl",
            ),
            (
                "dsh",
                json!({"api":"openai-responses","options":{"baseURL":url,"apiKey":secret},"models":{"demo":{"name":"Demo","limit":{"context":8192,"output":2048}}}}),
                "/options/baseURL",
            ),
        ];
        for (app, settings, path) in cases {
            let ok = |args: &[&str]| {
                let response = call(args);
                assert_eq!(response["ok"], true, "{app} {}: {response}", args[1]);
                assert!(
                    !response.to_string().contains(secret),
                    "{app} leaked credentials"
                );
                response["data"].clone()
            };
            let mut row =
                json!({"id":"fixture","name":"Demo","category":"custom","settingsConfig":settings});
            if app == "agy" {
                let view = ok(&["providers", "editor-view", app, &settings.to_string(), "{}"]);
                row["settingsConfig"]["liveConfig"] = view["settings"]["liveConfig"].clone();
                ok(&[
                    "providers",
                    "add-editor",
                    app,
                    &row.to_string(),
                    "true",
                    &json!({"base":view["settings"]}).to_string(),
                ]);
            } else {
                ok(&["providers", "add", app, &row.to_string(), "true"]);
            }
            let mut edit = ok(&["providers", "list", app])["fixture"].clone();
            assert!(edit.to_string().contains("[redacted]"), "{app}: {edit}");
            if app == "copilot" {
                assert_eq!(
                    edit["settingsConfig"]["models"][0]["maxContextWindowTokens"],
                    8192
                );
            }
            let changed = "https://new.example.test/v1";
            if app == "agy" {
                let view = ok(&[
                    "providers",
                    "editor-view",
                    app,
                    &edit["settingsConfig"].to_string(),
                    r#"{"providerId":"fixture"}"#,
                ]);
                edit["settingsConfig"] = view["settings"].clone();
                edit["settingsConfig"]["liveConfig"]["userSettings"] = json!({"theme":"dark"});
                *edit["settingsConfig"].pointer_mut(path).unwrap() = json!(changed);
                ok(&[
                    "providers",
                    "update-editor",
                    app,
                    &edit.to_string(),
                    "-",
                    &json!({"base":view["settings"]}).to_string(),
                ]);
                let live =
                    std::fs::read_to_string(crate::agy_config::gateway_config_path()).unwrap();
                assert!(
                    live.contains("dark") && live.contains(secret) && !live.contains("[redacted]")
                );
            } else {
                *edit["settingsConfig"].pointer_mut(path).unwrap() = json!(changed);
                ok(&["providers", "update", app, &edit.to_string(), "-"]);
            }
            let saved = ok(&["providers", "state", app])["providers"]["fixture"].clone();
            assert_eq!(
                saved["settingsConfig"].pointer(path),
                Some(&json!(changed)),
                "{app}"
            );
            let db_row = || {
                crate::Database::init()
                    .unwrap()
                    .get_provider_by_id("fixture", &app.parse().unwrap())
                    .unwrap()
                    .unwrap()
                    .settings_config
            };
            let before = db_row();
            assert!(
                before.to_string().contains(secret) && !before.to_string().contains("[redacted]"),
                "{app}"
            );
            let live_path = match app {
                "kimi" => crate::kimi_config::config_path(),
                "agy" => crate::agy_config::gateway_config_path(),
                "claude-desktop" => crate::claude_desktop_config::get_config_library_path()
                    .unwrap()
                    .join(format!("{}.json", crate::claude_desktop_config::PROFILE_ID)),
                "copilot" => crate::copilot_config::providers_path(),
                "workbuddy" => crate::workbuddy_config::config_path(),
                "codebuddy" => crate::codebuddy_config::config_path(),
                "zcode" => crate::zcode_config::get_zcode_provider_config_path(),
                "qoder" => crate::qoder_config::data_dir(crate::qoder_config::current_edition())
                    .join("settings.json"),
                "dsh" => crate::dsh_config::config_path(),
                _ => unreachable!(),
            };
            assert!(live_path.starts_with(root), "{app}");
            let live = std::fs::read_to_string(&live_path).unwrap();
            assert!(
                live.contains("new.example.test") && !live.contains("[redacted]"),
                "{app} live config"
            );
            let credentials = if app == "dsh" {
                std::fs::read_to_string(crate::dsh_config::credentials_path()).unwrap()
            } else {
                live.clone()
            };
            assert!(credentials.contains(secret), "{app} live credentials");
            let mut official = saved.clone();
            official["category"] = json!("official");
            assert_eq!(
                call(&["providers", "update", app, &official.to_string(), "-"])["ok"],
                false,
                "{app}"
            );
            let mut invalid = saved.clone();
            invalid["settingsConfig"]["unexpectedApiKey"] = json!("[redacted]");
            assert_eq!(
                call(&["providers", "update", app, &invalid.to_string(), "-"])["ok"],
                false,
                "{app}"
            );
            assert_eq!(db_row(), before, "{app}");
            assert_eq!(std::fs::read_to_string(&live_path).unwrap(), live);
            if app == "zcode" {
                let mut incompatible: Value = serde_json::from_str(&live).unwrap();
                incompatible["schemaVersion"] = json!(99);
                std::fs::write(&live_path, incompatible.to_string()).unwrap();
                let mut rejected = saved;
                *rejected["settingsConfig"].pointer_mut(path).unwrap() = json!(url);
                let result = call(&["providers", "update", app, &rejected.to_string(), "-"]);
                assert_eq!(result["ok"], false);
                assert!(result.to_string().contains("schemaVersion"));
                assert_eq!(db_row(), before);
                assert_eq!(
                    std::fs::read_to_string(&live_path).unwrap(),
                    incompatible.to_string()
                );
            }
        }
    }

    struct EnvVarGuard {
        key: &'static str,
        previous: Option<std::ffi::OsString>,
    }

    impl EnvVarGuard {
        fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
            let previous = std::env::var_os(key);
            std::env::set_var(key, value);
            Self { key, previous }
        }

        fn remove(key: &'static str) -> Self {
            let previous = std::env::var_os(key);
            std::env::remove_var(key);
            Self { key, previous }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            match self.previous.take() {
                Some(value) => std::env::set_var(self.key, value),
                None => std::env::remove_var(self.key),
            }
        }
    }

    #[test]
    fn parse_bool_arg_accepts_helper_wire_values() {
        assert_eq!(parse_bool_arg("true"), Ok(true));
        assert_eq!(parse_bool_arg("1"), Ok(true));
        assert_eq!(parse_bool_arg("false"), Ok(false));
        assert_eq!(parse_bool_arg("0"), Ok(false));
    }

    #[test]
    fn omp_capability_and_native_state_commands_are_registered() {
        let status = run_command(&["status".into()]);
        assert!(status["data"]["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "omp"));
        for (args, code) in [
            (
                vec!["providers", "current-state", "claude"],
                "providers_current_state_failed",
            ),
            (
                vec!["providers", "update-usage-script", "claude", "id", "{}"],
                "providers_update_usage_script_failed",
            ),
        ] {
            let response = run_command(&args.into_iter().map(str::to_string).collect::<Vec<_>>());
            assert_eq!(response["error"]["code"], code);
        }
    }

    #[test]
    #[serial_test::serial]
    fn omp_helper_uses_native_membership_and_restores_redacted_script_credentials() {
        let home = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("CC_SWITCH_TEST_HOME", home.path());
        let _agent = crate::omp_config::test_support::TestAgentDir::new();
        let agent = crate::omp_config::get_omp_agent_dir().unwrap();
        std::fs::write(
            agent.join("config.yml"),
            "modelRoles:\n  default: native/model-a\n",
        )
        .unwrap();
        let provider = serde_json::json!({
            "id":"native", "name":"Native", "settingsConfig": {
                "api":"openai-completions", "baseUrl":"https://example.com/v1", "apiKey":"remote-native-key", "models":[{"id":"model-a"}]
            }, "meta":{"usage_script":{"enabled":true,"language":"javascript","code":"return []","apiKey":"remote-script-key"}}
        });
        commands::add_provider(crate::app_config::AppType::Omp, &provider.to_string(), true)
            .unwrap();
        let response = run_command(&["providers".into(), "current-state".into(), "omp".into()]);
        assert_eq!(
            response["data"]["enabledProviderIds"],
            serde_json::json!(["native"])
        );
        assert_eq!(response["data"]["defaultProviderId"], "native");
        let native_before = std::fs::read(agent.join("models.yml")).unwrap();
        let redacted = commands::list_providers(crate::app_config::AppType::Omp).unwrap();
        let serialized = serde_json::to_string(&redacted).unwrap();
        assert!(!serialized.contains("remote-native-key"));
        assert!(!serialized.contains("remote-script-key"));
        let script = serde_json::json!({"enabled":true,"language":"javascript","code":"return [1]","apiKey":"[redacted]"});
        assert!(commands::update_pi_provider_usage_script(
            crate::app_config::AppType::Omp,
            "native",
            &script.to_string()
        )
        .unwrap());
        let db = crate::database::Database::init().unwrap();
        let saved = db
            .get_provider_by_id("native", &crate::app_config::AppType::Omp)
            .unwrap()
            .unwrap();
        assert_eq!(
            saved.meta.unwrap().usage_script.unwrap().api_key.as_deref(),
            Some("remote-script-key")
        );
        assert_eq!(
            std::fs::read(agent.join("models.yml")).unwrap(),
            native_before
        );
    }

    #[test]
    fn set_auto_failover_rejects_invalid_bool_before_touching_state() {
        let args = vec![
            "routing-config".to_string(),
            "set-auto-failover".to_string(),
            "claude".to_string(),
            "enabled".to_string(),
        ];

        let response = run_command(&args);

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(false));
        assert_eq!(
            response
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str),
            Some("routing_auto_failover_set_failed")
        );
    }

    #[cfg(feature = "proxy-runtime")]
    #[test]
    #[serial_test::serial]
    fn routing_app_preflight_command_returns_stable_payload() {
        let dir = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("CC_SWITCH_TEST_HOME", dir.path());
        let response = run_command(&[
            "routing-config".to_string(),
            "app-preflight".to_string(),
            "claude".to_string(),
        ]);

        if response.get("ok").and_then(Value::as_bool) == Some(true) {
            assert_eq!(
                response
                    .get("data")
                    .and_then(|data| data.get("appType"))
                    .and_then(Value::as_str),
                Some("claude")
            );
            assert!(response
                .get("data")
                .and_then(|data| data.get("canEnable"))
                .and_then(Value::as_bool)
                .is_some());
        } else {
            assert_eq!(
                response
                    .get("error")
                    .and_then(|error| error.get("code"))
                    .and_then(Value::as_str),
                Some("routing_app_preflight_failed")
            );
        }
    }

    #[test]
    fn status_advertises_usage_capabilities() {
        let response = run_command(&["status".to_string()]);
        let capabilities = response
            .get("data")
            .and_then(|data| data.get("capabilities"))
            .and_then(Value::as_array)
            .expect("status capabilities");

        for capability in ["usage", "usage-manual-session-sync"] {
            assert!(
                capabilities.iter().any(|value| value == capability),
                "status must advertise {capability}",
            );
        }
    }

    #[test]
    fn status_advertises_auth_capabilities() {
        let response = run_command(&["status".to_string()]);
        let capabilities = response
            .get("data")
            .and_then(|data| data.get("capabilities"))
            .and_then(Value::as_array)
            .expect("status capabilities");

        for capability in ["auth", "auth-targeted-relogin", "auth-cancel-login"] {
            assert!(capabilities.iter().any(|value| value == capability));
        }
    }

    #[test]
    fn status_advertises_codex_config_only_capability() {
        let response = run_command(&["status".to_string()]);
        let capabilities = response
            .get("data")
            .and_then(|data| data.get("capabilities"))
            .and_then(Value::as_array)
            .expect("status capabilities");

        assert!(capabilities
            .iter()
            .any(|capability| capability == "codex-config-only"));
    }

    #[test]
    fn auth_start_login_accepts_legacy_and_targeted_wire_shapes() {
        let legacy = run_command(&[
            "auth".to_string(),
            "start-login".to_string(),
            "unsupported".to_string(),
            "-".to_string(),
        ]);
        let targeted = run_command(&[
            "auth".to_string(),
            "start-login".to_string(),
            "github_copilot".to_string(),
            "-".to_string(),
            "account-1".to_string(),
        ]);

        for response in [legacy, targeted] {
            assert_eq!(response.get("ok").and_then(Value::as_bool), Some(false));
            assert_eq!(
                response.pointer("/error/code").and_then(Value::as_str),
                Some("auth_start_login_failed")
            );
        }
    }

    #[test]
    fn auth_cancel_returns_false_for_an_unknown_codex_device_code() {
        let response = run_command(&[
            "auth".to_string(),
            "cancel".to_string(),
            "codex_oauth".to_string(),
            "missing-device-code".to_string(),
        ]);

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(response.get("data").and_then(Value::as_bool), Some(false));
    }

    #[test]
    fn circuit_reset_rejects_non_routable_apps_before_opening_state() {
        let error = commands::reset_routing_circuit_breaker("opencode", "any").unwrap_err();
        assert!(error.contains("不支持本地路由"), "{error}");
    }

    #[test]
    fn status_advertises_profiles_capability() {
        let response = run_command(&["status".to_string()]);
        let capabilities = response
            .get("data")
            .and_then(|data| data.get("capabilities"))
            .and_then(Value::as_array)
            .expect("status capabilities");

        assert!(capabilities
            .iter()
            .any(|capability| capability == "profiles"));
    }

    #[test]
    fn status_withholds_legacy_editor_and_advertises_reachability_only() {
        let response = run_command(&["status".to_string()]);
        let capabilities = response
            .get("data")
            .and_then(|data| data.get("capabilities"))
            .and_then(Value::as_array)
            .expect("status capabilities");

        assert!(!capabilities
            .iter()
            .any(|capability| capability == "common-config"));
        assert!(!capabilities
            .iter()
            .any(|capability| capability == "stream-check"));
        assert!(capabilities
            .iter()
            .any(|capability| capability == "connectivity-check"));
    }

    #[test]
    fn retired_v3_commands_fail_without_parsing_or_writing_settings() {
        for args in [
            vec!["stream-check", "config"],
            vec!["stream-check", "set-config", "not-json"],
            vec!["routing-config", "default-cost-multiplier", "claude"],
            vec![
                "routing-config",
                "set-default-cost-multiplier",
                "claude",
                "2",
            ],
            vec![
                "config",
                "common-update-toml",
                "not-toml",
                "not-toml",
                "true",
            ],
        ] {
            let response = run_command(
                &args
                    .iter()
                    .map(|value| value.to_string())
                    .collect::<Vec<_>>(),
            );
            assert_eq!(response["ok"], false, "{response}");
            assert!(
                response["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("Unsupported retired command"),
                "{response}"
            );
        }
        let old_check = run_command(&[
            "stream-check".into(),
            "provider".into(),
            "claude".into(),
            "any".into(),
        ]);
        assert_eq!(
            old_check["ok"], false,
            "must not silently change an old real-model test into reachability"
        );
    }

    #[test]
    fn status_advertises_omo_capability() {
        let response = run_command(&["status".to_string()]);
        let capabilities = response
            .get("data")
            .and_then(|data| data.get("capabilities"))
            .and_then(Value::as_array)
            .expect("status capabilities");

        assert!(capabilities.iter().any(|capability| capability == "omo"));
    }

    #[test]
    fn status_advertises_provider_official_seed_capability() {
        let response = run_command(&["status".to_string()]);
        let capabilities = response
            .get("data")
            .and_then(|data| data.get("capabilities"))
            .and_then(Value::as_array)
            .expect("status capabilities");

        assert!(capabilities
            .iter()
            .any(|capability| capability == "provider-official-seed"));
    }

    #[test]
    fn profiles_update_rejects_invalid_bool_before_touching_state() {
        let response = run_command(&[
            "profiles".to_string(),
            "update".to_string(),
            "project-1".to_string(),
            "-".to_string(),
            "not-bool".to_string(),
            "-".to_string(),
        ]);

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(false));
        assert_eq!(
            response
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str),
            Some("profiles_update_failed")
        );
    }

    #[test]
    fn common_config_toml_update_command_is_explicitly_retired() {
        let response = run_command(&[
            "config".to_string(),
            "common-update-toml".to_string(),
            "[model_providers.x]\nname = \"x\"\n".to_string(),
            "[tui]\nnotifications = false\n".to_string(),
            "true".to_string(),
        ]);

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(false));
        assert_eq!(
            response["error"]["code"],
            "common_config_update_toml_failed"
        );
        assert!(response["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Unsupported retired command"));
    }

    #[test]
    fn omo_rejects_unknown_variant_before_touching_state() {
        let response = run_command(&[
            "omo".to_string(),
            "current-provider".to_string(),
            "not-omo".to_string(),
        ]);

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(false));
        assert_eq!(
            response
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str),
            Some("omo_current_failed")
        );
    }

    #[test]
    fn status_advertises_restore_preflight_capability() {
        let response = run_command(&["status".to_string()]);
        let capabilities = response
            .get("data")
            .and_then(|data| data.get("capabilities"))
            .and_then(Value::as_array)
            .expect("status capabilities");

        assert!(capabilities
            .iter()
            .any(|capability| capability == "restore-preflight"));
    }

    #[cfg(feature = "proxy-runtime")]
    #[test]
    fn status_advertises_routing_daemon_capability() {
        let response = run_command(&["status".to_string()]);
        let capabilities = response
            .get("data")
            .and_then(|data| data.get("capabilities"))
            .and_then(Value::as_array)
            .expect("status capabilities");

        assert!(capabilities
            .iter()
            .any(|capability| capability == "routing-daemon"));
    }

    #[test]
    fn status_advertises_provider_model_fetch_capability() {
        let response = run_command(&["status".to_string()]);
        let capabilities = response
            .get("data")
            .and_then(|data| data.get("capabilities"))
            .and_then(Value::as_array)
            .expect("status capabilities");

        assert!(capabilities
            .iter()
            .any(|capability| capability == "provider-model-fetch"));
        assert!(capabilities.iter().any(|capability| capability
            == crate::remote_capabilities::PROVIDER_MODEL_FETCH_DRAFT_CAPABILITY));
    }

    #[test]
    #[serial_test::serial]
    fn skills_missing_and_selected_checks_dispatch_in_an_isolated_home() {
        use crate::test_support::TestHome;
        use serde_json::json;
        let _home = TestHome::new();
        let call =
            |args: &[&str]| run_command(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let status = call(&["status"]);
        let capabilities = status["data"]["capabilities"].as_array().unwrap();
        for capability in ["skills-missing", "skills-selected-update"] {
            assert!(capabilities.contains(&json!(capability)));
        }
        for args in [
            vec!["skills", "missing"],
            vec!["skills", "remove-missing", r#"["absent"]"#],
        ] {
            let response = call(&args);
            assert_eq!(response["ok"], true, "{response}");
            assert_eq!(response["data"], json!([]));
        }
        for args in [
            vec!["skills", "check-updates"],
            vec!["skills", "check-updates", r#"["absent"]"#],
        ] {
            let response = call(&args);
            assert_eq!(response["ok"], true, "{response}");
            assert_eq!(response["data"]["updates"], json!([]));
            assert_eq!(response["data"]["failures"], json!([]));
        }
        for (command, code) in [
            ("check-updates", "skill_check_updates_failed"),
            ("remove-missing", "skill_remove_missing_failed"),
        ] {
            let response = call(&["skills", command, "{}"]);
            assert_eq!(response["ok"], false);
            assert_eq!(response["error"]["code"], code);
        }
    }

    #[test]
    fn status_advertises_opencode_runtime_models_only_with_dispatch_support() {
        let response = run_command(&["status".to_string()]);
        let capabilities = response
            .get("data")
            .and_then(|data| data.get("capabilities"))
            .and_then(Value::as_array)
            .expect("status capabilities");

        assert!(capabilities
            .iter()
            .any(|capability| capability == "opencode-runtime-models"));
    }

    #[test]
    fn opencode_runtime_models_command_is_registered() {
        let response = run_command(&["opencode".to_string(), "models".to_string()]);

        if response.get("ok").and_then(Value::as_bool) == Some(true) {
            assert!(response.get("data").and_then(Value::as_array).is_some());
        } else {
            assert_eq!(
                response
                    .get("error")
                    .and_then(|error| error.get("code"))
                    .and_then(Value::as_str),
                Some("opencode_models_failed")
            );
        }
    }

    #[test]
    fn providers_fetch_models_command_is_registered() {
        let response = run_command(&[
            "providers".to_string(),
            "fetch-models".to_string(),
            "not-an-app".to_string(),
            "provider-id".to_string(),
            "{}".to_string(),
        ]);

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(false));
        assert_eq!(
            response
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str),
            Some("invalid_app")
        );
    }

    #[test]
    #[serial_test::serial]
    fn providers_fetch_models_uses_saved_and_unsaved_credentials_without_writing_rows() {
        use crate::{database::Database, provider::Provider};
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let dir = tempfile::tempdir().expect("temp test home");
        let _home = EnvVarGuard::set("CC_SWITCH_TEST_HOME", dir.path());
        let db = Database::init().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
        let provider = Provider::with_id(
            "existing-fixture".into(),
            "Existing".into(),
            serde_json::json!({"options": {
                "apiKey": "fixture-saved", "baseURL": endpoint,
                "headers": {"X-Gateway-Token": "fixture-saved-header"}
            }}),
            None,
        );
        db.save_provider(&crate::app_config::AppType::Mcode, &provider)
            .unwrap();
        let before = db
            .get_all_providers(&crate::app_config::AppType::Mcode)
            .unwrap()
            .len();
        let worker = std::thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut lines = BufReader::new(&mut stream).lines();
                let request_line = lines.next().unwrap().unwrap();
                assert!(request_line.starts_with("GET /v1/models "));
                let headers: Vec<_> = lines
                    .map(Result::unwrap)
                    .take_while(|line| !line.is_empty())
                    .collect();
                let key = headers
                    .iter()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("authorization")
                            .then(|| value.trim().trim_start_matches("Bearer "))
                    })
                    .expect("authorization header");
                let gateway = headers
                    .iter()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("x-gateway-token")
                            .then(|| value.trim())
                    })
                    .unwrap_or("none");
                let body = serde_json::json!({"data": [{"id": format!("model-{key}-{gateway}")}]});
                let body = body.to_string();
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });

        for (id, key, header, expected) in [
            (
                "existing-fixture",
                " [redacted] ",
                "",
                "model-fixture-saved-fixture-saved-header",
            ),
            (
                "existing-fixture",
                " fixture-draft ",
                "fixture-draft-header",
                "model-fixture-draft-fixture-draft-header",
            ),
            ("", "fixture-new", "[redacted]", "model-fixture-new-none"),
        ] {
            let result = run_command(&[
                "providers".into(),
                "fetch-models".into(),
                "mcode".into(),
                id.into(),
                serde_json::json!({"baseUrl": (id.is_empty()).then_some(&endpoint), "apiKey": key, "requestHeaders": {"x-gateway-token": header}})
                    .to_string(),
            ]);
            assert_eq!(result["data"][0]["id"], expected, "{result}");
        }
        worker.join().unwrap();
        assert_eq!(
            db.get_all_providers(&crate::app_config::AppType::Mcode)
                .unwrap()
                .len(),
            before
        );
        assert_eq!(
            db.get_provider_by_id("existing-fixture", &crate::app_config::AppType::Mcode)
                .unwrap()
                .unwrap()
                .settings_config,
            provider.settings_config
        );
    }

    #[test]
    fn providers_query_usage_command_is_registered() {
        let response = run_command(&[
            "providers".to_string(),
            "query-usage".to_string(),
            "claude".to_string(),
            "__missing_provider__".to_string(),
        ]);

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(false));
        assert_eq!(
            response
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str),
            Some("providers_query_usage_failed")
        );
    }

    #[test]
    fn providers_test_usage_script_command_is_registered() {
        let response = run_command(&[
            "providers".to_string(),
            "test-usage-script".to_string(),
            "claude".to_string(),
            "__missing_provider__".to_string(),
            "not-json".to_string(),
        ]);

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(false));
        assert_eq!(
            response
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str),
            Some("providers_test_usage_script_failed")
        );
    }

    #[test]
    fn providers_ensure_official_command_is_registered() {
        let response = run_command(&[
            "providers".to_string(),
            "ensure-official".to_string(),
            "not-an-app".to_string(),
        ]);

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(false));
        assert_eq!(
            response
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str),
            Some("invalid_app")
        );
    }

    #[test]
    fn providers_editor_commands_are_registered() {
        let cases: Vec<Vec<String>> = vec![
            vec!["providers", "editor-view", "not-an-app", "{}", "{}"],
            vec!["providers", "add-editor", "not-an-app", "{}", "true", "{}"],
            vec!["providers", "update-editor", "not-an-app", "{}", "-", "{}"],
        ]
        .into_iter()
        .map(|case| case.into_iter().map(str::to_string).collect())
        .collect();

        for args in cases {
            let response = run_command(&args);
            assert_eq!(
                response
                    .get("error")
                    .and_then(|error| error.get("code"))
                    .and_then(Value::as_str),
                Some("invalid_app"),
                "{args:?} should reach its editor handler"
            );
        }
    }

    /// 远端编辑器契约：读出去必须脱敏，写回来必须能按库里那一行还原。
    /// 若不还原，`base` 里的 `[redacted]` 与 live 的真密钥不一致，三方比较会
    /// 当成外部改动并以默认 Refuse 策略整单拒绝，下面的保存就不会成功。
    #[test]
    #[serial_test::serial]
    fn helper_codex_editor_keeps_redacted_toml_credentials_and_rejects_unmatched_placeholders() {
        let dir = tempfile::tempdir().expect("temp test home");
        let _home = EnvVarGuard::set("CC_SWITCH_TEST_HOME", dir.path());
        let path = crate::codex_config::get_codex_config_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let live_text =
            "[[mcp_servers.gateway.oauth_headers]]\nAuthorization = 'fixture-live-credential'\n";
        std::fs::write(&path, live_text).unwrap();
        let stored_text = "model = 'fixture-model'\nmodel_provider = 'legacy'\n[model_providers.legacy]\nname = 'Fixture'\nbase_url = 'https://example.com/v1'\nexperimental_bearer_token = 'fixture-stored-credential'\n";
        let provider = crate::provider::Provider::with_id(
            "fixture-codex".into(),
            "Fixture".into(),
            serde_json::json!({ "config": stored_text, "auth": {} }),
            None,
        );
        let db = crate::Database::init().unwrap();
        db.save_provider(&crate::app_config::AppType::Codex, &provider)
            .unwrap();
        let app = crate::app_config::AppType::Codex;
        let rows = commands::list_providers(app.clone()).unwrap();
        let mut edited = rows["fixture-codex"].clone();
        assert!(!edited.to_string().contains("fixture-stored-credential"));
        let view = commands::editor_view(
            app.clone(),
            &edited["settingsConfig"].to_string(),
            r#"{"providerId":"fixture-codex"}"#,
        )
        .unwrap();
        let base = &view["settings"];
        let base_text = base["config"].as_str().unwrap();
        assert!(base_text.contains("[redacted]"));
        assert!(!base_text.contains("fixture-live-credential"));
        assert!(!base_text.contains("fixture-stored-credential"));
        edited["settingsConfig"] = base.clone();
        let editor = serde_json::json!({ "base": base }).to_string();

        edited["settingsConfig"]["config"] = serde_json::json!(format!(
            "{base_text}\n[unknown_service]\napi_key = '[redacted]'\n"
        ));
        assert!(commands::update_provider_from_editor(
            app.clone(),
            &edited.to_string(),
            None,
            &editor
        )
        .is_err());
        let unchanged = db
            .get_provider_by_id("fixture-codex", &crate::app_config::AppType::Codex)
            .unwrap()
            .unwrap();
        assert_eq!(unchanged.settings_config["config"], stored_text);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), live_text);

        edited["settingsConfig"]["config"] =
            serde_json::json!(base_text.replace("fixture-model", "new-fixture-model"));
        assert!(
            commands::update_provider_from_editor(app, &edited.to_string(), None, &editor).unwrap()
        );
        // The helper uses a separate database connection. Read the committed row
        // through a fresh connection, not the assertion above’s per-handle cache.
        let saved = crate::Database::init()
            .unwrap()
            .get_provider_by_id("fixture-codex", &crate::app_config::AppType::Codex)
            .unwrap()
            .unwrap();
        let saved_text = saved.settings_config["config"].as_str().unwrap();
        assert!(saved_text.contains("new-fixture-model"));
        assert!(saved_text.contains("fixture-stored-credential"));
        let written = std::fs::read_to_string(path).unwrap();
        assert!(written.contains("fixture-live-credential"));
        assert!(!written.contains("[redacted]"));
    }

    #[test]
    #[serial_test::serial]
    fn helper_editor_view_redacts_secrets_and_editor_save_restores_them() {
        let dir = tempfile::tempdir().expect("temp test home");
        let _home = EnvVarGuard::set("CC_SWITCH_TEST_HOME", dir.path());

        let provider = serde_json::json!({
            "id": "editor-provider",
            "name": "Editor Provider",
            "category": "custom",
            "settingsConfig": {
                "env": {
                    "ANTHROPIC_BASE_URL": "https://example.com",
                    "ANTHROPIC_AUTH_TOKEN": "sk-live-secret"
                }
            }
        });
        let seed = run_command(
            &["providers", "add", "claude", &provider.to_string(), "true"]
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>(),
        );
        assert_eq!(
            seed.get("ok").and_then(Value::as_bool),
            Some(true),
            "seeding provider failed: {seed}"
        );

        let view = run_command(
            &[
                "providers",
                "editor-view",
                "claude",
                &provider["settingsConfig"].to_string(),
                "{}",
            ]
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>(),
        );
        assert_eq!(
            view.get("ok").and_then(Value::as_bool),
            Some(true),
            "editor view failed: {view}"
        );
        let settings = view
            .pointer("/data/settings")
            .expect("editor view settings");
        assert_eq!(
            settings
                .pointer("/env/ANTHROPIC_AUTH_TOKEN")
                .and_then(Value::as_str),
            Some("[redacted]")
        );
        assert_eq!(
            settings
                .pointer("/env/ANTHROPIC_BASE_URL")
                .and_then(Value::as_str),
            Some("https://example.com")
        );
        assert!(
            !view.to_string().contains("sk-live-secret"),
            "editor view must not carry remote secrets to the desktop"
        );

        // 桌面端会把列表里那行（已脱敏）和编辑器显示的 base 一起送回来。
        let mut redacted_provider = provider.clone();
        redacted_provider["settingsConfig"]["env"]["ANTHROPIC_AUTH_TOKEN"] =
            serde_json::json!("[redacted]");
        let editor_save = serde_json::json!({ "base": settings });
        let saved = run_command(
            &[
                "providers",
                "update-editor",
                "claude",
                &redacted_provider.to_string(),
                "-",
                &editor_save.to_string(),
            ]
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>(),
        );
        assert_eq!(
            saved.get("ok").and_then(Value::as_bool),
            Some(true),
            "saving with a redacted base should restore the row secret instead of refusing: {saved}"
        );

        let db = crate::Database::init().expect("helper database");
        let row = db
            .get_provider_by_id("editor-provider", &crate::app_config::AppType::Claude)
            .expect("row query")
            .expect("saved row");
        assert_eq!(
            row.settings_config
                .pointer("/env/ANTHROPIC_AUTH_TOKEN")
                .and_then(Value::as_str),
            Some("sk-live-secret"),
            "the restored secret must remain in the row"
        );
    }

    #[test]
    #[serial_test::serial]
    fn providers_ensure_official_restores_grokbuild_seed_in_helper_database() {
        let dir = tempfile::tempdir().expect("temp test home");
        let _home = EnvVarGuard::set("CC_SWITCH_TEST_HOME", dir.path());

        let ensure = run_command(&[
            "providers".to_string(),
            "ensure-official".to_string(),
            "grokbuild".to_string(),
        ]);
        let list = run_command(&[
            "providers".to_string(),
            "list".to_string(),
            "grokbuild".to_string(),
        ]);

        assert_eq!(ensure.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(ensure.get("data").and_then(Value::as_bool), Some(true));
        let provider = list
            .pointer("/data/grokbuild-official")
            .expect("fixed Grok Build official seed");
        assert_eq!(
            provider.get("id").and_then(Value::as_str),
            Some("grokbuild-official")
        );
        assert_eq!(
            provider.get("category").and_then(Value::as_str),
            Some("official")
        );
        assert_eq!(
            provider
                .pointer("/settingsConfig/config")
                .and_then(Value::as_str),
            Some("")
        );
        assert!(
            dir.path().join(".cc-switch-remote/cc-switch.db").exists(),
            "helper seed restore should only write the isolated remote database"
        );
    }

    #[test]
    #[serial_test::serial]
    fn openclaw_scan_health_command_is_registered() {
        let dir = tempfile::tempdir().expect("temp test home");
        let previous_home = std::env::var_os("CC_SWITCH_TEST_HOME");
        std::env::set_var("CC_SWITCH_TEST_HOME", dir.path());

        let response = run_command(&["openclaw".to_string(), "scan-health".to_string()]);

        match previous_home {
            Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
            None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
        }

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(true));
        assert!(response.get("data").and_then(Value::as_array).is_some());
    }

    #[test]
    #[serial_test::serial]
    fn codex_oauth_models_command_is_registered() {
        let dir = tempfile::tempdir().expect("temp test home");
        let previous_home = std::env::var_os("CC_SWITCH_TEST_HOME");
        std::env::set_var("CC_SWITCH_TEST_HOME", dir.path());

        let response = run_command(&[
            "auth".to_string(),
            "models".to_string(),
            "codex_oauth".to_string(),
            "__missing_codex_oauth_account__".to_string(),
        ]);

        match previous_home {
            Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
            None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
        }

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(false));
        assert_eq!(
            response
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str),
            Some("codex_oauth_models_failed")
        );
    }

    #[test]
    #[serial_test::serial]
    fn copilot_models_command_is_registered() {
        let dir = tempfile::tempdir().expect("temp test home");
        let previous_home = std::env::var_os("CC_SWITCH_TEST_HOME");
        std::env::set_var("CC_SWITCH_TEST_HOME", dir.path());

        let response = run_command(&[
            "auth".to_string(),
            "models".to_string(),
            "github_copilot".to_string(),
            "-".to_string(),
        ]);

        match previous_home {
            Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
            None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
        }

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(false));
        assert_eq!(
            response
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str),
            Some("copilot_models_failed")
        );
    }

    #[test]
    #[serial_test::serial]
    fn codex_oauth_quota_command_is_registered() {
        let dir = tempfile::tempdir().expect("temp test home");
        let previous_home = std::env::var_os("CC_SWITCH_TEST_HOME");
        std::env::set_var("CC_SWITCH_TEST_HOME", dir.path());

        let response = run_command(&[
            "auth".to_string(),
            "quota".to_string(),
            "codex_oauth".to_string(),
            "__missing_codex_oauth_account__".to_string(),
        ]);

        match previous_home {
            Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
            None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
        }

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(
            response
                .get("data")
                .and_then(|data| data.get("credentialStatus"))
                .and_then(Value::as_str),
            Some("expired")
        );
    }

    #[test]
    #[serial_test::serial]
    fn xai_oauth_quota_command_is_registered() {
        let dir = tempfile::tempdir().expect("temp test home");
        let previous_home = std::env::var_os("CC_SWITCH_TEST_HOME");
        std::env::set_var("CC_SWITCH_TEST_HOME", dir.path());

        let response = run_command(&[
            "auth".to_string(),
            "quota".to_string(),
            "xai_oauth".to_string(),
            "__missing_xai_oauth_account__".to_string(),
        ]);

        match previous_home {
            Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
            None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
        }

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(
            response
                .get("data")
                .and_then(|data| data.get("credentialStatus"))
                .and_then(Value::as_str),
            Some("expired")
        );
    }

    #[test]
    #[serial_test::serial]
    fn copilot_usage_command_is_registered() {
        let dir = tempfile::tempdir().expect("temp test home");
        let previous_home = std::env::var_os("CC_SWITCH_TEST_HOME");
        std::env::set_var("CC_SWITCH_TEST_HOME", dir.path());

        let response = run_command(&[
            "auth".to_string(),
            "usage".to_string(),
            "github_copilot".to_string(),
            "__missing_copilot_account__".to_string(),
        ]);

        match previous_home {
            Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
            None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
        }

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(false));
        assert_eq!(
            response
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str),
            Some("copilot_usage_failed")
        );
    }

    #[test]
    fn subscription_quota_command_is_registered() {
        let response = run_command(&[
            "subscription".to_string(),
            "quota".to_string(),
            "__unknown_tool__".to_string(),
        ]);

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(
            response
                .get("data")
                .and_then(|data| data.get("credentialStatus"))
                .and_then(Value::as_str),
            Some("not_found")
        );
    }

    #[test]
    fn import_export_preflight_sql_b64_returns_report() {
        let settings = serde_json::json!({
            "auth": {},
            "config": "notify = [\"/Users/test/.codex/hook\", \"turn-ended\"]\n"
        });
        let escaped = settings.to_string().replace('\'', "''");
        let sql = format!(
            "INSERT INTO \"providers\" (\"id\",\"app_type\",\"name\",\"settings_config\",\"meta\",\"is_current\",\"category\") VALUES ('newapi','codex','NewAPI','{escaped}','{{}}',1,'third_party');"
        );
        let encoded = {
            use base64::{engine::general_purpose::STANDARD, Engine as _};
            STANDARD.encode(sql)
        };

        let response = run_command(&[
            "import-export".to_string(),
            "preflight-sql-b64".to_string(),
            encoded,
            "sql-file".to_string(),
        ]);

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(
            response
                .pointer("/data/hasBlockingRisks")
                .and_then(Value::as_bool),
            Some(true)
        );
    }

    #[test]
    #[serial_test::serial]
    fn auth_status_returns_remote_managed_auth_state() {
        let dir = tempfile::tempdir().expect("temp test home");
        let previous_home = std::env::var_os("CC_SWITCH_TEST_HOME");
        std::env::set_var("CC_SWITCH_TEST_HOME", dir.path());

        let response = run_command(&[
            "auth".to_string(),
            "status".to_string(),
            "github_copilot".to_string(),
        ]);

        match previous_home {
            Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
            None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
        }

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(
            response
                .get("data")
                .and_then(|data| data.get("provider"))
                .and_then(Value::as_str),
            Some("github_copilot")
        );
        assert_eq!(
            response
                .get("data")
                .and_then(|data| data.get("authenticated"))
                .and_then(Value::as_bool),
            Some(false)
        );
    }

    #[test]
    fn usage_request_logs_rejects_invalid_pagination() {
        let args = vec![
            "usage".to_string(),
            "request-logs".to_string(),
            "{}".to_string(),
            "page".to_string(),
            "20".to_string(),
        ];

        let response = run_command(&args);

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(false));
        assert_eq!(
            response
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str),
            Some("usage_request_logs_failed")
        );
    }

    #[test]
    fn usage_balance_command_is_registered() {
        let response = run_command(&[
            "usage".to_string(),
            "balance".to_string(),
            "not-json".to_string(),
        ]);

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(false));
        assert_eq!(
            response
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str),
            Some("usage_balance_failed")
        );
    }

    #[test]
    fn usage_coding_plan_quota_command_is_registered() {
        let response = run_command(&[
            "usage".to_string(),
            "coding-plan-quota".to_string(),
            "not-json".to_string(),
        ]);

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(false));
        assert_eq!(
            response
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str),
            Some("usage_coding_plan_quota_failed")
        );
    }

    #[test]
    #[serial_test::serial]
    fn usage_models_dev_commands_are_registered() {
        let dir = tempfile::tempdir().expect("temp test home");
        let previous_home = std::env::var_os("CC_SWITCH_TEST_HOME");
        std::env::set_var("CC_SWITCH_TEST_HOME", dir.path());

        let state = run_command(&["usage".to_string(), "models-dev-state".to_string()]);
        let save = run_command(&[
            "usage".to_string(),
            "models-dev-save".to_string(),
            serde_json::json!({
                "autoSyncEnabled": true,
                "includeCommonModels": false,
                "selectedModelKeys": ["openai/gpt-5"],
                "excludedCommonModelKeys": [],
                "lastSyncAt": null,
                "lastSyncError": null
            })
            .to_string(),
        ]);
        let batch = run_command(&[
            "usage".to_string(),
            "model-pricing-batch".to_string(),
            serde_json::json!([{
                "modelId": "gpt-5-test",
                "displayName": "GPT-5 Test",
                "inputCostPerMillion": "1",
                "outputCostPerMillion": "2",
                "cacheReadCostPerMillion": "0.1",
                "cacheCreationCostPerMillion": "0.2"
            }])
            .to_string(),
        ]);
        let record = run_command(&[
            "usage".to_string(),
            "models-dev-record".to_string(),
            serde_json::json!({
                "syncedAt": 123,
                "error": null
            })
            .to_string(),
        ]);

        match previous_home {
            Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
            None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
        }

        for response in [&state, &save, &batch, &record] {
            assert_eq!(response.get("ok").and_then(Value::as_bool), Some(true));
            assert!(response.get("data").is_some());
        }
        assert_eq!(
            state
                .pointer("/data/config/autoSyncEnabled")
                .and_then(Value::as_bool),
            Some(crate::services::model_pricing::ModelsDevSyncConfig::default().auto_sync_enabled)
        );
        assert_eq!(batch.get("data").and_then(Value::as_u64), Some(1));
    }

    #[test]
    #[serial_test::serial]
    fn usage_sync_session_returns_stable_empty_result() {
        let dir = tempfile::tempdir().expect("temp test home");
        let previous_home = std::env::var_os("CC_SWITCH_TEST_HOME");
        let previous_xdg_data_home = std::env::var_os("XDG_DATA_HOME");
        let previous_opencode_db = std::env::var_os("OPENCODE_DB");
        let previous_disable_sync = std::env::var_os("CC_SWITCH_DISABLE_SESSION_SYNC_FOR_TESTS");
        std::env::set_var("CC_SWITCH_TEST_HOME", dir.path());
        std::env::set_var("XDG_DATA_HOME", dir.path().join("xdg-data"));
        std::env::set_var("OPENCODE_DB", dir.path().join("missing-opencode.db"));
        std::env::set_var("CC_SWITCH_DISABLE_SESSION_SYNC_FOR_TESTS", "1");

        let response = run_command(&["usage".to_string(), "manual-session-sync".to_string()]);
        let legacy_response = run_command(&["usage".to_string(), "sync-session".to_string()]);

        match previous_home {
            Some(value) => std::env::set_var("CC_SWITCH_TEST_HOME", value),
            None => std::env::remove_var("CC_SWITCH_TEST_HOME"),
        }
        match previous_xdg_data_home {
            Some(value) => std::env::set_var("XDG_DATA_HOME", value),
            None => std::env::remove_var("XDG_DATA_HOME"),
        }
        match previous_opencode_db {
            Some(value) => std::env::set_var("OPENCODE_DB", value),
            None => std::env::remove_var("OPENCODE_DB"),
        }
        match previous_disable_sync {
            Some(value) => std::env::set_var("CC_SWITCH_DISABLE_SESSION_SYNC_FOR_TESTS", value),
            None => std::env::remove_var("CC_SWITCH_DISABLE_SESSION_SYNC_FOR_TESTS"),
        }

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(
            response
                .get("data")
                .and_then(|data| data.get("imported"))
                .and_then(Value::as_u64),
            Some(0)
        );
        assert!(response
            .get("data")
            .and_then(|data| data.get("errors"))
            .and_then(Value::as_array)
            .is_some());
        assert_eq!(
            legacy_response.get("ok").and_then(Value::as_bool),
            Some(true),
            "the legacy helper command remains compatible",
        );
    }

    #[test]
    #[serial_test::serial]
    fn usage_sync_session_imports_grok_usage_through_shared_sync() {
        let dir = tempfile::tempdir().expect("temp test home");
        let _home = EnvVarGuard::set("CC_SWITCH_TEST_HOME", dir.path());
        let _xdg = EnvVarGuard::set("XDG_DATA_HOME", dir.path().join("xdg-data"));
        let _opencode = EnvVarGuard::set("OPENCODE_DB", dir.path().join("missing-opencode.db"));
        let _sync_enabled = EnvVarGuard::remove("CC_SWITCH_DISABLE_SESSION_SYNC_FOR_TESTS");
        let session_dir = dir
            .path()
            .join(".grok/sessions/test-project/helper-session");
        std::fs::create_dir_all(&session_dir).expect("create Grok session directory");
        std::fs::write(
            session_dir.join("updates.jsonl"),
            concat!(
                r#"{"timestamp":1000000000,"method":"_x.ai/session/update","params":{"update":{"sessionUpdate":"turn_completed","prompt_id":"helper-prompt","usage":{"modelUsage":{"grok-4.5-build":{"inputTokens":100,"outputTokens":10,"cachedReadTokens":0,"apiDurationMs":5,"costUsdTicks":1000000}}}}}}"#,
                "\n"
            ),
        )
        .expect("write Grok usage fixture");

        let response = run_command(&["usage".to_string(), "sync-session".to_string()]);

        assert_eq!(response.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(
            response
                .get("data")
                .and_then(|data| data.get("imported"))
                .and_then(Value::as_u64),
            Some(1)
        );

        let db_path = dir.path().join(".cc-switch-remote/cc-switch.db");
        assert!(
            db_path.exists(),
            "helper database should stay under the isolated remote home: {}",
            db_path.display()
        );
        let conn = rusqlite::Connection::open(&db_path).expect("open helper database");
        let (request_id, app_type, data_source): (String, String, String) = conn
            .query_row(
                "SELECT request_id, app_type, data_source
                 FROM proxy_request_logs",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("query imported Grok usage");
        assert_eq!(
            request_id,
            "grok_session:helper-session:helper-prompt:grok-4.5-build"
        );
        assert_eq!(app_type, "grokbuild");
        assert_eq!(data_source, "grok_session");
    }

    #[test]
    #[serial_test::serial]
    fn usage_sync_session_imports_codex_rollouts_idempotently_through_shared_sync() {
        let dir = tempfile::tempdir().expect("temp test home");
        let _home = EnvVarGuard::set("CC_SWITCH_TEST_HOME", dir.path());
        let _xdg = EnvVarGuard::set("XDG_DATA_HOME", dir.path().join("xdg-data"));
        let _opencode = EnvVarGuard::set("OPENCODE_DB", dir.path().join("missing-opencode.db"));
        let _sync_enabled = EnvVarGuard::remove("CC_SWITCH_DISABLE_SESSION_SYNC_FOR_TESTS");
        // Database::init prunes detail older than 30 days. Keep this fixture
        // inside that window; testing historical rollups is a separate target.
        let started = chrono::Utc::now() - chrono::Duration::minutes(5);
        let timestamp = |seconds| (started + chrono::Duration::seconds(seconds)).to_rfc3339();
        let sessions = dir
            .path()
            .join(".codex/sessions")
            .join(started.format("%Y/%m/%d").to_string());
        std::fs::create_dir_all(&sessions).expect("create Codex session directory");

        let session_a = "00000000-0000-4000-8000-0000000000a1";
        let session_b = "00000000-0000-4000-8000-0000000000b2";
        let write_rollout = |session_id: &str, first: u64, second: u64| {
            let path = sessions.join(format!(
                "rollout-{}-{session_id}.jsonl",
                started.format("%Y-%m-%dT%H-%M-%S")
            ));
            let lines = [
                serde_json::json!({
                    "timestamp": timestamp(0),
                    "type": "session_meta",
                    "payload": { "id": session_id, "source": "cli" }
                }),
                serde_json::json!({
                    "timestamp": timestamp(1),
                    "type": "turn_context",
                    "payload": { "model": "gpt-5.6-sol" }
                }),
                serde_json::json!({
                    "timestamp": timestamp(2),
                    "type": "event_msg",
                    "payload": { "type": "token_count", "info": {
                        "total_token_usage": {
                            "input_tokens": first,
                            "cached_input_tokens": first / 2,
                            "output_tokens": first / 10,
                            "total_tokens": first + first / 10
                        }
                    }}
                }),
                serde_json::json!({
                    "timestamp": timestamp(4),
                    "type": "event_msg",
                    "payload": { "type": "token_count", "info": {
                        "total_token_usage": {
                            "input_tokens": second,
                            "cached_input_tokens": second / 2,
                            "output_tokens": second / 10,
                            "total_tokens": second + second / 10
                        }
                    }}
                }),
            ]
            .into_iter()
            .map(|value| value.to_string())
            .collect::<Vec<_>>()
            .join("\n")
                + "\n";
            std::fs::write(path, lines).expect("write Codex rollout");
        };
        write_rollout(session_a, 100, 150);
        write_rollout(session_b, 1_000, 1_300);

        let command = ["usage".to_string(), "sync-session".to_string()];
        let first = run_command(&command);
        let second = run_command(&command);

        assert_eq!(first.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(
            first.pointer("/data/imported").and_then(Value::as_u64),
            Some(4)
        );
        assert_eq!(second.get("ok").and_then(Value::as_bool), Some(true));
        assert_eq!(
            second.pointer("/data/imported").and_then(Value::as_u64),
            Some(0)
        );
        assert_eq!(
            second.pointer("/data/skipped").and_then(Value::as_u64),
            Some(0)
        );

        let db_path = dir.path().join(".cc-switch-remote/cc-switch.db");
        let conn = rusqlite::Connection::open(&db_path).expect("open helper database");
        let rows = conn
            .prepare(
                "SELECT session_id, input_tokens FROM proxy_request_logs
                 WHERE data_source = 'codex_session'
                 ORDER BY session_id, request_id",
            )
            .expect("prepare usage query")
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .expect("query helper usage")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect helper usage");
        assert_eq!(
            rows,
            vec![
                (session_a.to_string(), 100),
                (session_a.to_string(), 50),
                (session_b.to_string(), 1_000),
                (session_b.to_string(), 300),
            ],
            "the helper must expose the shared per-session delta behavior"
        );
        let cursor_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM session_log_sync WHERE last_line_offset = 4",
                [],
                |row| row.get(0),
            )
            .expect("query persisted helper cursors");
        assert_eq!(cursor_count, 2);
    }

    #[test]
    fn serve_command_error_does_not_poison_the_next_request() {
        let failed = serve::handle_line(r#"{"id":"bad","command":["missing"]}"#);
        assert!(!failed.ok);
        assert_eq!(failed.id, "bad");

        // `run_stdio` writes each command response and continues its input
        // loop. Exercising the next dispatch after a command-level error
        // guards the helper protocol contract: only transport/IO failures end
        // a long-lived session.
        let next = serve::handle_line(r#"{"id":"next","command":["status"]}"#);
        assert!(next.ok, "command errors must not tear down helper dispatch");
        assert_eq!(next.id, "next");
        assert!(next.data.is_some());
    }

    #[test]
    #[serial_test::serial]
    fn serve_accepts_unit_success_without_data_payload() {
        let dir = tempfile::tempdir().expect("temp test home");
        let _home = EnvVarGuard::set("CC_SWITCH_TEST_HOME", dir.path());

        let response = serve::handle_line(
            r#"{"id":"unit","command":["routing-config","set-global-outbound","-"]}"#,
        );

        assert!(response.ok, "unit-returning helper commands are successful");
        assert_eq!(response.id, "unit");
        assert_eq!(response.data, Some(Value::Null));
        assert!(response.error.is_none());
    }

    #[test]
    #[serial_test::serial]
    fn status_metadata_skips_all_initialization_and_writes() {
        let dir = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("CC_SWITCH_TEST_HOME", dir.path());
        for args in [
            vec!["status".into()],
            vec!["--json".into(), "status".into()],
        ] {
            let result = run_entry_with_hooks(
                &args,
                || panic!("metadata must not retry migrations"),
                || panic!("metadata must not serve"),
            );
            match result {
                CliRunResult::Json(value) => {
                    assert_eq!(value["ok"], true);
                    assert!(value["data"]["version"].is_string());
                }
                _ => panic!("expected metadata"),
            }
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }

    #[test]
    #[serial_test::serial]
    fn status_metadata_does_not_touch_newer_schema_database_or_store_override() {
        let dir = tempfile::tempdir().unwrap();
        let _home = EnvVarGuard::set("CC_SWITCH_TEST_HOME", dir.path());
        let config = dir.path().join(if cfg!(debug_assertions) {
            ".cc-switch-remote-dev"
        } else {
            ".cc-switch-remote"
        });
        std::fs::create_dir_all(&config).unwrap();
        let db_path = config.join("cc-switch.db");
        let connection = rusqlite::Connection::open(&db_path).unwrap();
        connection
            .pragma_update(None, "user_version", 9999)
            .unwrap();
        connection
            .execute_batch(
                "CREATE TABLE sentinel(value TEXT); INSERT INTO sentinel VALUES ('unchanged');",
            )
            .unwrap();
        drop(connection);
        let original = std::fs::read(&db_path).unwrap();
        let override_path = config.join("app_paths.json");
        let store = r#"{"app_config_dir_override":"do-not-follow-this-test-override"}"#;
        std::fs::write(&override_path, store).unwrap();
        let result = run_entry(&["--json".into(), "status".into()]);
        assert!(matches!(result, CliRunResult::Json(ref value) if value["ok"] == true));
        assert_eq!(std::fs::read(&db_path).unwrap(), original);
        assert_eq!(std::fs::read_to_string(&override_path).unwrap(), store);
        assert_eq!(std::fs::read_dir(&config).unwrap().count(), 2);
    }

    #[test]
    #[serial_test::serial]
    fn one_shot_and_serve_run_the_shared_pending_migration_retry_at_startup() {
        let dir = tempfile::tempdir().expect("temp test home");
        let _home = EnvVarGuard::set("CC_SWITCH_TEST_HOME", dir.path());
        let one_shot_attempts = std::sync::atomic::AtomicUsize::new(0);
        let one_shot = run_entry_with_hooks(
            &["unsupported-test-command".to_string()],
            || {
                one_shot_attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            },
            || unreachable!("one-shot must not enter serve"),
        );
        assert!(matches!(one_shot, CliRunResult::Json(_)));
        assert_eq!(
            one_shot_attempts.load(std::sync::atomic::Ordering::SeqCst),
            1
        );

        let serve_attempts = std::sync::atomic::AtomicUsize::new(0);
        let serve_calls = std::sync::atomic::AtomicUsize::new(0);
        let served = run_entry_with_hooks(
            &["serve".to_string()],
            || {
                serve_attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            },
            || {
                serve_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            },
        );
        assert!(matches!(served, CliRunResult::Served));
        assert_eq!(serve_attempts.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(serve_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}

pub fn run_entry(args: &[String]) -> CliRunResult {
    run_entry_with_hooks(
        args,
        crate::settings::retry_pending_codex_history_migration,
        serve::run_stdio,
    )
}

fn run_entry_with_hooks<M, S>(args: &[String], migration_retry: M, serve_runner: S) -> CliRunResult
where
    M: FnOnce() -> Result<(), crate::error::AppError>,
    S: FnOnce() -> std::io::Result<()>,
{
    // Metadata must be available without config copies, pending migrations, DB
    // initialization or proxy setup (including when the installed DB is newer).
    let args = normalize_args(args);
    if args == ["status"] {
        return CliRunResult::Json(run_command(&args));
    }
    if let Err(error) = crate::config::ensure_remote_app_config_dir_initialized() {
        return CliRunResult::Json(
            serde_json::to_value(types::err::<()>(
                "app_config_dir_init_failed",
                error.to_string(),
            ))
            .expect("serialize app config dir init error"),
        );
    }
    if let Err(error) = migration_retry() {
        log::warn!("Codex history migration remains pending for helper startup retry: {error}");
    }
    if let Err(error) = commands::init_global_outbound_proxy_from_db() {
        return CliRunResult::Json(
            serde_json::to_value(types::err::<()>("global_outbound_proxy_init_failed", error))
                .expect("serialize global outbound proxy init error"),
        );
    }

    if args == ["serve"] {
        return match serve_runner() {
            Ok(()) => CliRunResult::Served,
            Err(error) => CliRunResult::Json(
                serde_json::to_value(types::err::<()>("serve_failed", error.to_string()))
                    .expect("serialize serve error"),
            ),
        };
    }
    CliRunResult::Json(run_command(&args))
}

fn normalize_args(args: &[String]) -> Vec<String> {
    args.iter()
        .filter(|arg| arg.as_str() != "--json")
        .cloned()
        .collect()
}

fn parse_bool_arg(value: &str) -> Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(format!("Invalid boolean value: {value}")),
    }
}

fn run_auth_start_login(
    auth_provider: &str,
    github_domain: &str,
    target_account_id: Option<&str>,
) -> Value {
    let github_domain = (github_domain != "-").then_some(github_domain);
    match commands::auth_start_login(auth_provider, github_domain, target_account_id) {
        Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize auth start login"),
        Err(message) => serde_json::to_value(types::err::<()>("auth_start_login_failed", message))
            .expect("serialize auth start login error"),
    }
}

pub(crate) fn run_command(args: &[String]) -> Value {
    match args {
        [cmd] if cmd == "status" => serde_json::to_value(types::ok(commands::status_payload()))
            .expect("serialize status response"),
        [group, cmd, app] if group == "providers" && cmd == "list" => match app.parse() {
            Ok(app_type) => match commands::list_providers(app_type) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize providers"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("providers_list_failed", message))
                        .expect("serialize provider error")
                }
            },
            Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                .expect("serialize invalid app error"),
        },
        [group, cmd, app] if group == "providers" && cmd == "current" => match app.parse() {
            Ok(app_type) => match commands::current_provider(app_type) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize current"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("providers_current_failed", message))
                        .expect("serialize provider current error")
                }
            },
            Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                .expect("serialize invalid app error"),
        },
        [group, cmd, app] if group == "providers" && cmd == "state" => match app.parse() {
            Ok(app_type) => match commands::provider_state(app_type) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize state"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("providers_state_failed", message))
                        .expect("serialize provider state error")
                }
            },
            Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                .expect("serialize invalid app error"),
        },
        [group, cmd, app, id] if group == "providers" && cmd == "switch" => match app.parse() {
            Ok(app_type) => match commands::switch_provider(app_type, id) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize switch"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("providers_switch_failed", message))
                        .expect("serialize provider switch error")
                }
            },
            Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                .expect("serialize invalid app error"),
        },
        [group, cmd, app, provider_json, add_to_live] if group == "providers" && cmd == "add" => {
            match app.parse() {
                Ok(app_type) => {
                    let add_to_live = add_to_live != "false";
                    match commands::add_provider(app_type, provider_json, add_to_live) {
                        Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize add"),
                        Err(message) => {
                            serde_json::to_value(types::err::<()>("providers_add_failed", message))
                                .expect("serialize provider add error")
                        }
                    }
                }
                Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                    .expect("serialize invalid app error"),
            }
        }
        [group, cmd, app, settings_json, options_json]
            if group == "providers" && cmd == "editor-view" =>
        {
            match app.parse() {
                Ok(app_type) => match commands::editor_view(app_type, settings_json, options_json) {
                    Ok(value) => {
                        serde_json::to_value(types::ok(value)).expect("serialize editor view")
                    }
                    Err(message) => serde_json::to_value(types::err::<()>(
                        "providers_editor_view_failed",
                        message,
                    ))
                    .expect("serialize editor view error"),
                },
                Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                    .expect("serialize invalid app error"),
            }
        }
        [group, cmd, app, provider_json, add_to_live, editor_save_json]
            if group == "providers" && cmd == "add-editor" =>
        {
            match app.parse() {
                Ok(app_type) => {
                    let add_to_live = add_to_live != "false";
                    match commands::add_provider_from_editor(
                        app_type,
                        provider_json,
                        add_to_live,
                        editor_save_json,
                    ) {
                        Ok(value) => serde_json::to_value(types::ok(value))
                            .expect("serialize provider add editor"),
                        Err(message) => serde_json::to_value(types::err::<()>(
                            "providers_add_editor_failed",
                            message,
                        ))
                        .expect("serialize provider add editor error"),
                    }
                }
                Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                    .expect("serialize invalid app error"),
            }
        }
        [group, cmd, app, provider_json, original_id, editor_save_json]
            if group == "providers" && cmd == "update-editor" =>
        {
            match app.parse() {
                Ok(app_type) => {
                    let original_id = if original_id == "-" {
                        None
                    } else {
                        Some(original_id.as_str())
                    };
                    match commands::update_provider_from_editor(
                        app_type,
                        provider_json,
                        original_id,
                        editor_save_json,
                    ) {
                        Ok(value) => serde_json::to_value(types::ok(value))
                            .expect("serialize provider update editor"),
                        Err(message) => serde_json::to_value(types::err::<()>(
                            "providers_update_editor_failed",
                            message,
                        ))
                        .expect("serialize provider update editor error"),
                    }
                }
                Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                    .expect("serialize invalid app error"),
            }
        }
        [group, cmd, app] if group == "providers" && cmd == "ensure-official" => {
            match app.parse() {
                Ok(app_type) => match commands::ensure_official_provider(app_type) {
                    Ok(value) => {
                        serde_json::to_value(types::ok(value)).expect("serialize ensure official")
                    }
                    Err(message) => serde_json::to_value(types::err::<()>(
                        "providers_ensure_official_failed",
                        message,
                    ))
                    .expect("serialize ensure official error"),
                },
                Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                    .expect("serialize invalid app error"),
            }
        }
        [group, cmd, app, provider_json, original_id]
            if group == "providers" && cmd == "update" =>
        {
            match app.parse() {
                Ok(app_type) => {
                    let original_id = if original_id == "-" {
                        None
                    } else {
                        Some(original_id.as_str())
                    };
                    match commands::update_provider(app_type, provider_json, original_id) {
                        Ok(value) => {
                            serde_json::to_value(types::ok(value)).expect("serialize update")
                        }
                        Err(message) => serde_json::to_value(types::err::<()>(
                            "providers_update_failed",
                            message,
                        ))
                        .expect("serialize provider update error"),
                    }
                }
                Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                    .expect("serialize invalid app error"),
            }
        }
        [group, cmd] if group == "providers" && cmd == "opencode-default-model" => {
            match commands::opencode_default_model() {
                Ok(data) => serde_json::to_value(types::ok(data)).expect("serialize OpenCode model"),
                Err(message) => serde_json::to_value(types::err::<()>("opencode_default_model_failed", message)).expect("serialize OpenCode model error"),
            }
        }
        [group, cmd, model] if group == "providers" && cmd == "set-opencode-default-model" => {
            match commands::set_opencode_default_model(model) {
                Ok(()) => serde_json::to_value(types::ok(())).expect("serialize OpenCode model write"),
                Err(message) => serde_json::to_value(types::err::<()>("opencode_default_model_set_failed", message)).expect("serialize OpenCode model write error"),
            }
        }
        [group, cmd, app] if group == "providers" && cmd == "current-state" => {
            let result = app.parse::<crate::app_config::AppType>().map_err(|e| e.to_string()).and_then(commands::pi_current_state);
            match result {
                Ok(data) => serde_json::to_value(types::ok(data)).expect("serialize native state"),
                Err(message) => serde_json::to_value(types::err::<()>("providers_current_state_failed", message)).expect("serialize native state error"),
            }
        }
        [group, cmd, app, id, script] if group == "providers" && cmd == "update-usage-script" => {
            let result = app.parse::<crate::app_config::AppType>().map_err(|e| e.to_string()).and_then(|app| commands::update_pi_provider_usage_script(app, id, script));
            match result {
                Ok(data) => serde_json::to_value(types::ok(data)).expect("serialize native usage script"),
                Err(message) => serde_json::to_value(types::err::<()>("providers_update_usage_script_failed", message)).expect("serialize native usage error"),
            }
        }
        [group, cmd, app, id] if group == "providers" && cmd == "delete" => match app.parse() {
            Ok(app_type) => match commands::delete_provider(app_type, id) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize delete"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("providers_delete_failed", message))
                        .expect("serialize provider delete error")
                }
            },
            Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                .expect("serialize invalid app error"),
        },
        [group, cmd, app, id] if group == "providers" && cmd == "remove-live" => match app.parse()
        {
            Ok(app_type) => match commands::remove_provider_from_live_config(app_type, id) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize remove live")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "providers_remove_live_failed",
                    message,
                ))
                .expect("serialize provider remove live error"),
            },
            Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                .expect("serialize invalid app error"),
        },
        [group, cmd, app] if group == "providers" && cmd == "live-ids" => match app.parse() {
            Ok(app_type) => match commands::live_provider_ids(app_type) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize live ids"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("providers_live_ids_failed", message))
                        .expect("serialize provider live ids error")
                }
            },
            Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                .expect("serialize invalid app error"),
        },
        [group, cmd, app, provider_id, options_json]
            if group == "providers" && cmd == "fetch-models" =>
        {
            match app.parse() {
                Ok(app_type) => {
                    match commands::fetch_models_for_provider(app_type, provider_id, options_json) {
                        Ok(value) => serde_json::to_value(types::ok(value))
                            .expect("serialize fetched models"),
                        Err(message) => serde_json::to_value(types::err::<()>(
                            "providers_fetch_models_failed",
                            message,
                        ))
                        .expect("serialize provider fetch models error"),
                    }
                }
                Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                    .expect("serialize invalid app error"),
            }
        }
        [group, cmd, app, provider_id] if group == "providers" && cmd == "query-usage" => {
            match app.parse() {
                Ok(app_type) => match commands::query_provider_usage(app_type, provider_id) {
                    Ok(value) => {
                        serde_json::to_value(types::ok(value)).expect("serialize provider usage")
                    }
                    Err(message) => serde_json::to_value(types::err::<()>(
                        "providers_query_usage_failed",
                        message,
                    ))
                    .expect("serialize provider usage error"),
                },
                Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                    .expect("serialize invalid app error"),
            }
        }
        [group, cmd, app, provider_id, options_json]
            if group == "providers" && cmd == "test-usage-script" =>
        {
            match app.parse() {
                Ok(app_type) => {
                    match commands::test_usage_script(app_type, provider_id, options_json) {
                        Ok(value) => serde_json::to_value(types::ok(value))
                            .expect("serialize usage script test"),
                        Err(message) => serde_json::to_value(types::err::<()>(
                            "providers_test_usage_script_failed",
                            message,
                        ))
                        .expect("serialize usage script test error"),
                    }
                }
                Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                    .expect("serialize invalid app error"),
            }
        }
        [group, cmd, app] if group == "providers" && cmd == "import" => match app.parse() {
            Ok(app_type) => match commands::import_providers(app_type) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize import"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("providers_import_failed", message))
                        .expect("serialize provider import error")
                }
            },
            Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                .expect("serialize invalid app error"),
        },
        [group, cmd] if group == "import-export" && cmd == "export-sql" => {
            match commands::export_database_sql() {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize sql export"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("import_export_export_failed", message))
                        .expect("serialize sql export error")
                }
            }
        }
        [group, cmd, encoded_sql] if group == "import-export" && cmd == "import-sql-b64" => {
            match commands::import_database_sql_b64(encoded_sql) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize sql import"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("import_export_import_failed", message))
                        .expect("serialize sql import error")
                }
            }
        }
        [group, cmd, encoded_sql, source]
            if group == "import-export" && cmd == "preflight-sql-b64" =>
        {
            let source = serde_json::from_str::<crate::remote_restore_preflight::SourceKind>(
                &format!("\"{source}\""),
            )
            .unwrap_or(crate::remote_restore_preflight::SourceKind::SqlFile);
            match commands::preflight_database_sql_b64(encoded_sql, source) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize import preflight")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "import_export_preflight_failed",
                    message,
                ))
                .expect("serialize import preflight error"),
            }
        }
        [group, cmd, encoded_sql, mode]
            if group == "import-export" && cmd == "import-sql-b64-mode" =>
        {
            let mode = serde_json::from_str::<crate::remote_restore_preflight::RestoreMode>(
                &format!("\"{mode}\""),
            )
            .unwrap_or(crate::remote_restore_preflight::RestoreMode::Exact);
            match commands::import_database_sql_b64_with_mode(encoded_sql, mode) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize import with mode")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("import_export_import_failed", message))
                        .expect("serialize import with mode error")
                }
            }
        }
        [group, cmd] if group == "import-export" && cmd == "create-backup" => {
            match commands::create_database_backup() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize backup create")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("backup_create_failed", message))
                        .expect("serialize backup create error")
                }
            }
        }
        [group, cmd] if group == "import-export" && cmd == "backups" => {
            match commands::list_database_backups() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize backup list")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("backup_list_failed", message))
                        .expect("serialize backup list error")
                }
            }
        }
        [group, cmd, filename] if group == "import-export" && cmd == "restore-backup" => {
            match commands::restore_database_backup(filename) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize backup restore")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("backup_restore_failed", message))
                        .expect("serialize backup restore error")
                }
            }
        }
        [group, cmd, old_filename, new_name]
            if group == "import-export" && cmd == "rename-backup" =>
        {
            match commands::rename_database_backup(old_filename, new_name) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize backup rename")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("backup_rename_failed", message))
                        .expect("serialize backup rename error")
                }
            }
        }
        [group, cmd, filename] if group == "import-export" && cmd == "delete-backup" => {
            match commands::delete_database_backup(filename) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize backup delete")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("backup_delete_failed", message))
                        .expect("serialize backup delete error")
                }
            }
        }
        [group, cmd, tools_json] if group == "tools" && cmd == "versions" => {
            match commands::tool_versions(tools_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize tool versions")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("tools_versions_failed", message))
                        .expect("serialize tool versions error")
                }
            }
        }
        [group, cmd, action, tools_json] if group == "tools" && cmd == "run" => {
            match commands::run_tool_lifecycle_action(tools_json, action) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize tool lifecycle")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("tools_lifecycle_failed", message))
                        .expect("serialize tool lifecycle error")
                }
            }
        }
        [group, cmd, tools_json] if group == "tools" && cmd == "probe-installations" => {
            match commands::probe_tool_installations(tools_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize tool probe")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("tools_probe_failed", message))
                        .expect("serialize tool probe error")
                }
            }
        }
        [group, cmd, tools_json] if group == "tools" && cmd == "installations" => {
            match commands::list_tool_installations(tools_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize tool installs")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("tools_installations_failed", message))
                        .expect("serialize tool installs error")
                }
            }
        }
        [group, cmd, app, provider_id] if group == "connectivity-check" && cmd == "provider" => {
            match app.parse() {
                Ok(app_type) => match commands::stream_check_provider(app_type, provider_id) {
                    Ok(value) => {
                        serde_json::to_value(types::ok(value)).expect("serialize stream check")
                    }
                    Err(message) => {
                        serde_json::to_value(types::err::<()>("stream_check_failed", message))
                            .expect("serialize stream check error")
                    }
                },
                Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                    .expect("serialize invalid app error"),
            }
        }
        // ===== app-mode：应用页模式行（直连 / 路由 / 聚合），复用 mode::controller =====
        [group, cmd, app_type] if group == "app-mode" && cmd == "get" => {
            match commands::app_mode_view(app_type) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize app mode view")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("app_mode_get_failed", message))
                        .expect("serialize app mode view error")
                }
            }
        }
        [group, cmd, app_type, stack] if group == "app-mode" && cmd == "enter" => {
            match parse_bool_arg(stack) {
                Ok(stack) => match commands::app_mode_enter(app_type, stack, None) {
                    Ok(()) => {
                        serde_json::to_value(types::ok(())).expect("serialize app mode enter")
                    }
                    Err(message) => {
                        serde_json::to_value(types::err::<()>("app_mode_enter_failed", message))
                            .expect("serialize app mode enter error")
                    }
                },
                Err(message) => {
                    serde_json::to_value(types::err::<()>("invalid_argument", message))
                        .expect("serialize app mode enter argument error")
                }
            }
        }
        [group, cmd, app_type, stack, route] if group == "app-mode" && cmd == "enter" => {
            let parsed = parse_bool_arg(stack);
            match parsed {
                Ok(stack) => {
                    let route = if route == "-" { None } else { Some(route.as_str()) };
                    match commands::app_mode_enter(app_type, stack, route) {
                        Ok(()) => {
                            serde_json::to_value(types::ok(())).expect("serialize app mode enter")
                        }
                        Err(message) => serde_json::to_value(types::err::<()>(
                            "app_mode_enter_failed",
                            message,
                        ))
                        .expect("serialize app mode enter error"),
                    }
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("invalid_argument", message))
                        .expect("serialize app mode enter argument error")
                }
            }
        }
        [group, cmd, app_type] if group == "app-mode" && cmd == "exit" => {
            match commands::app_mode_exit(app_type) {
                Ok(()) => serde_json::to_value(types::ok(())).expect("serialize app mode exit"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("app_mode_exit_failed", message))
                        .expect("serialize app mode exit error")
                }
            }
        }
        [group, cmd, app_type, provider_id] if group == "app-mode" && cmd == "set-route" => {
            match commands::app_mode_set_route(app_type, provider_id) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize app mode route"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("app_mode_set_route_failed", message))
                        .expect("serialize app mode route error")
                }
            }
        }
        [group, cmd, app_type] if group == "app-mode" && cmd == "direct-provider" => {
            match commands::app_mode_direct_provider(app_type) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize app mode direct provider"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "app_mode_direct_provider_failed",
                    message,
                ))
                .expect("serialize app mode direct provider error"),
            }
        }
        [group, cmd] if group == "app-mode" && cmd == "takeover-status" => {
            match commands::app_mode_takeover_status() {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize app mode takeover status"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "app_mode_takeover_status_failed",
                    message,
                ))
                .expect("serialize app mode takeover status error"),
            }
        }
        [group, cmd, stack] if group == "app-mode" && cmd == "exit-apps-in-mode" => {
            match parse_bool_arg(stack) {
                Ok(stack) => match commands::app_mode_exit_apps_in_mode(stack) {
                    Ok(value) => serde_json::to_value(types::ok(value))
                        .expect("serialize app mode exit apps"),
                    Err(message) => serde_json::to_value(types::err::<()>(
                        "app_mode_exit_apps_failed",
                        message,
                    ))
                    .expect("serialize app mode exit apps error"),
                },
                Err(message) => {
                    serde_json::to_value(types::err::<()>("invalid_argument", message))
                        .expect("serialize app mode exit apps argument error")
                }
            }
        }
        [group, cmd, app_type] if group == "app-mode" && cmd == "stack" => {
            match commands::app_mode_stack(app_type) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize app mode stack")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("app_mode_stack_failed", message))
                        .expect("serialize app mode stack error")
                }
            }
        }
        [group, cmd, app_type, provider_id, enabled]
            if group == "app-mode" && cmd == "set-stack-member" =>
        {
            match parse_bool_arg(enabled) {
                Ok(enabled) => match commands::app_mode_set_stack_member(
                    app_type,
                    provider_id,
                    enabled,
                ) {
                    Ok(value) => serde_json::to_value(types::ok(value))
                        .expect("serialize app mode stack member"),
                    Err(message) => serde_json::to_value(types::err::<()>(
                        "app_mode_set_stack_member_failed",
                        message,
                    ))
                    .expect("serialize app mode stack member error"),
                },
                Err(message) => {
                    serde_json::to_value(types::err::<()>("invalid_argument", message))
                        .expect("serialize app mode stack member argument error")
                }
            }
        }
        [group, cmd] if group == "app-mode" && cmd == "adopt-codex-catalog" => {
            match commands::app_mode_adopt_codex_catalog() {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize app mode adopt codex catalog"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "app_mode_adopt_codex_catalog_failed",
                    message,
                ))
                .expect("serialize app mode adopt codex catalog error"),
            }
        }
        [group, cmd] if group == "app-mode" && cmd == "restart-codex-daemon" => {
            match commands::app_mode_restart_codex_daemon() {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize app mode restart codex daemon"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "app_mode_restart_codex_daemon_failed",
                    message,
                ))
                .expect("serialize app mode restart codex daemon error"),
            }
        }
        [group, cmd] if group == "stream-check" && cmd == "config" => {
            match commands::get_stream_check_config() {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize stream check config"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("stream_check_config_failed", message))
                        .expect("serialize stream check config error")
                }
            }
        }
        [group, cmd, config_json] if group == "stream-check" && cmd == "set-config" => {
            match commands::save_stream_check_config(config_json) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize stream check config save"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("stream_check_config_failed", message))
                        .expect("serialize stream check config save error")
                }
            }
        }
        [group, cmd, params_json] if group == "usage" && cmd == "summary" => {
            match commands::usage_summary(params_json) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize usage summary"),
                Err(message) => serde_json::to_value(types::err::<()>("usage_summary_failed", message))
                    .expect("serialize usage summary error"),
            }
        }
        [group, cmd, params_json] if group == "usage" && cmd == "summary-by-app" => {
            match commands::usage_summary_by_app(params_json) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize usage summary by app"),
                Err(message) => serde_json::to_value(types::err::<()>("usage_summary_by_app_failed", message))
                    .expect("serialize usage summary by app error"),
            }
        }
        [group, cmd, params_json] if group == "usage" && cmd == "first-date" => {
            match commands::usage_first_date(params_json) {
                Ok(data) => serde_json::to_value(types::ok(data)).expect("serialize first date"),
                Err(message) => serde_json::to_value(types::err::<()>("usage_first_date_failed", message)).expect("serialize first date error"),
            }
        }
        [group, cmd, params_json] if group == "usage" && cmd == "trends" => {
            match commands::usage_trends(params_json) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize usage trends"),
                Err(message) => serde_json::to_value(types::err::<()>("usage_trends_failed", message))
                    .expect("serialize usage trends error"),
            }
        }
        [group, cmd, params_json] if group == "usage" && cmd == "provider-stats" => {
            match commands::usage_provider_stats(params_json) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize usage provider stats"),
                Err(message) => serde_json::to_value(types::err::<()>("usage_provider_stats_failed", message))
                    .expect("serialize usage provider stats error"),
            }
        }
        [group, cmd, params_json] if group == "usage" && cmd == "model-stats" => {
            match commands::usage_model_stats(params_json) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize usage model stats"),
                Err(message) => serde_json::to_value(types::err::<()>("usage_model_stats_failed", message))
                    .expect("serialize usage model stats error"),
            }
        }
        [group, cmd, filters_json, page, page_size] if group == "usage" && cmd == "request-logs" => {
            match (page.parse::<u32>(), page_size.parse::<u32>()) {
                (Ok(page), Ok(page_size)) => match commands::usage_request_logs(filters_json, page, page_size) {
                    Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize usage request logs"),
                    Err(message) => serde_json::to_value(types::err::<()>("usage_request_logs_failed", message))
                        .expect("serialize usage request logs error"),
                },
                _ => serde_json::to_value(types::err::<()>(
                    "usage_request_logs_failed",
                    "Invalid request log pagination arguments",
                ))
                .expect("serialize usage request logs pagination error"),
            }
        }
        [group, cmd, request_id] if group == "usage" && cmd == "request-detail" => {
            match commands::usage_request_detail(request_id) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize usage request detail"),
                Err(message) => serde_json::to_value(types::err::<()>("usage_request_detail_failed", message))
                    .expect("serialize usage request detail error"),
            }
        }
        [group, cmd] if group == "usage" && cmd == "data-sources" => {
            match commands::usage_data_sources() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize usage data sources")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("usage_data_sources_failed", message))
                        .expect("serialize usage data sources error")
                }
            }
        }
        [group, cmd]
            if group == "usage" && matches!(cmd.as_str(), "sync-session" | "manual-session-sync") =>
        {
            match commands::usage_sync_session() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize usage session sync")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("usage_session_sync_failed", message))
                        .expect("serialize usage session sync error")
                }
            }
        }
        [group, cmd] if group == "usage" && cmd == "rebuild-codex" => {
            match commands::usage_rebuild_codex() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize Codex usage rebuild")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("usage_rebuild_codex_failed", message))
                        .expect("serialize Codex usage rebuild error")
                }
            }
        }
        [group, cmd] if group == "usage" && cmd == "model-pricing" => {
            match commands::usage_model_pricing() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize usage model pricing")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("usage_model_pricing_failed", message))
                        .expect("serialize usage model pricing error")
                }
            }
        }
        [group, cmd, entries_json] if group == "usage" && cmd == "model-pricing-batch" => {
            match commands::usage_update_model_pricing_batch(entries_json) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize usage model pricing batch"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "usage_model_pricing_batch_failed",
                    message,
                ))
                .expect("serialize usage model pricing batch error"),
            }
        }
        [group, cmd] if group == "usage" && cmd == "models-dev-state" => {
            match commands::usage_models_dev_state() {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize models.dev sync state"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "usage_models_dev_state_failed",
                    message,
                ))
                .expect("serialize models.dev sync state error"),
            }
        }
        [group, cmd, config_json] if group == "usage" && cmd == "models-dev-save" => {
            match commands::usage_models_dev_save(config_json) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize models.dev sync config save"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "usage_models_dev_save_failed",
                    message,
                ))
                .expect("serialize models.dev sync config save error"),
            }
        }
        [group, cmd, result_json] if group == "usage" && cmd == "models-dev-record" => {
            match commands::usage_models_dev_record(result_json) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize models.dev sync result"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "usage_models_dev_record_failed",
                    message,
                ))
                .expect("serialize models.dev sync result error"),
            }
        }
        [group, cmd, model_id, display_name, input_cost, output_cost, cache_read_cost, cache_creation_cost]
            if group == "usage" && cmd == "update-model-pricing" =>
        {
            match commands::usage_update_model_pricing(
                model_id,
                display_name,
                input_cost,
                output_cost,
                cache_read_cost,
                cache_creation_cost,
            ) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize usage model pricing update"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "usage_model_pricing_update_failed",
                    message,
                ))
                .expect("serialize usage model pricing update error"),
            }
        }
        [group, cmd, options_json] if group == "usage" && cmd == "balance" => {
            match commands::get_balance(options_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize usage balance")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "usage_balance_failed",
                    message,
                ))
                .expect("serialize usage balance error"),
            }
        }
        [group, cmd, options_json] if group == "usage" && cmd == "coding-plan-quota" => {
            match commands::get_coding_plan_quota(options_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize coding plan quota")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "usage_coding_plan_quota_failed",
                    message,
                ))
                .expect("serialize coding plan quota error"),
            }
        }
        [group, cmd, model_id] if group == "usage" && cmd == "delete-model-pricing" => {
            match commands::usage_delete_model_pricing(model_id) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize usage model pricing delete"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "usage_model_pricing_delete_failed",
                    message,
                ))
                .expect("serialize usage model pricing delete error"),
            }
        }
        [group, cmd] if group == "settings" && cmd == "get" => {
            serde_json::to_value(types::ok(commands::get_settings())).expect("serialize settings")
        }
        [group, cmd] if group == "settings" && cmd == "app-config-dir" => {
            serde_json::to_value(types::ok(commands::get_app_config_dir()))
                .expect("serialize app config dir")
        }
        [group, cmd, path] if group == "settings" && cmd == "set-app-config-dir" => {
            match commands::set_app_config_dir(path) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize app config dir save")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("app_config_dir_failed", message))
                        .expect("serialize app config dir error")
                }
            }
        }
        [group, cmd] if group == "profiles" && cmd == "list" => match commands::list_profiles() {
            Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize profiles"),
            Err(message) => serde_json::to_value(types::err::<()>("profiles_list_failed", message))
                .expect("serialize profiles list error"),
        },
        [group, cmd, name, scope] if group == "profiles" && cmd == "create" => {
            match commands::create_profile(name, scope) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize profile"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("profiles_create_failed", message))
                        .expect("serialize profiles create error")
                }
            }
        }
        [group, cmd, id, name, resnapshot, scope] if group == "profiles" && cmd == "update" => {
            let name = if name == "-" { None } else { Some(name.as_str()) };
            let resnapshot = if resnapshot == "-" {
                Ok(None)
            } else {
                parse_bool_arg(resnapshot).map(Some)
            };
            match resnapshot {
                Ok(resnapshot) => {
                    let scope = if scope == "-" {
                        None
                    } else {
                        Some(scope.as_str())
                    };
                    match commands::update_profile(id, name, resnapshot, scope) {
                        Ok(value) => {
                            serde_json::to_value(types::ok(value)).expect("serialize profile")
                        }
                        Err(message) => serde_json::to_value(types::err::<()>(
                            "profiles_update_failed",
                            message,
                        ))
                        .expect("serialize profiles update error"),
                    }
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "profiles_update_failed",
                    message,
                ))
                .expect("serialize profiles update error"),
            }
        }
        [group, cmd, id] if group == "profiles" && cmd == "delete" => {
            match commands::delete_profile(id) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize profile"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("profiles_delete_failed", message))
                        .expect("serialize profiles delete error")
                }
            }
        }
        [group, cmd, id, scope] if group == "profiles" && cmd == "apply" => {
            match commands::apply_profile(id, scope) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize profile"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("profiles_apply_failed", message))
                        .expect("serialize profiles apply error")
                }
            }
        }
        [group, cmd, scope] if group == "profiles" && cmd == "clear-current" => {
            match commands::clear_current_profile(scope) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize profile"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "profiles_clear_current_failed",
                    message,
                ))
                .expect("serialize profiles clear current error"),
            }
        }
        [group, cmd, app_type] if group == "config" && cmd == "common-get" => {
            match commands::get_common_config_snippet(app_type) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize common config")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "common_config_get_failed",
                    message,
                ))
                .expect("serialize common config get error"),
            }
        }
        [group, cmd, app_type, snippet] if group == "config" && cmd == "common-set" => {
            match commands::set_common_config_snippet(app_type, snippet) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize common config")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "common_config_set_failed",
                    message,
                ))
                .expect("serialize common config set error"),
            }
        }
        [group, cmd, config_toml, snippet_toml, enabled]
            if group == "config" && cmd == "common-update-toml" =>
        {
            match parse_bool_arg(enabled)
                .and_then(|enabled| {
                    commands::update_toml_common_config_snippet(
                        config_toml,
                        snippet_toml,
                        enabled,
                    )
                }) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize common config")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "common_config_update_toml_failed",
                    message,
                ))
                .expect("serialize common config update toml error"),
            }
        }
        [group, cmd, app_type, settings_config]
            if group == "config" && cmd == "common-extract" =>
        {
            let settings_config = if settings_config == "-" {
                None
            } else {
                Some(settings_config.as_str())
            };
            match commands::extract_common_config_snippet(app_type, settings_config) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize common config")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "common_config_extract_failed",
                    message,
                ))
                .expect("serialize common config extract error"),
            }
        }
        [group, cmd, variant] if group == "omo" && cmd == "read-local-file" => {
            match commands::read_omo_local_file(variant) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize omo file"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("omo_read_failed", message))
                        .expect("serialize omo read error")
                }
            }
        }
        [group, cmd, variant] if group == "omo" && cmd == "current-provider" => {
            match commands::get_current_omo_provider_id(variant) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize omo current"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("omo_current_failed", message))
                        .expect("serialize omo current error")
                }
            }
        }
        [group, cmd, variant] if group == "omo" && cmd == "disable-current" => {
            match commands::disable_current_omo(variant) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize omo disable"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("omo_disable_failed", message))
                        .expect("serialize omo disable error")
                }
            }
        }
        [group, cmd, settings_json] if group == "settings" && cmd == "save" => {
            match commands::save_settings(settings_json) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize settings"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("settings_save_failed", message))
                        .expect("serialize settings error")
                }
            }
        }
        [group, cmd, auth_provider, github_domain]
            if group == "auth" && cmd == "start-login" =>
        {
            run_auth_start_login(auth_provider, github_domain, None)
        }
        [group, cmd, auth_provider, github_domain, target_account_id]
            if group == "auth" && cmd == "start-login" =>
        {
            let target_account_id = (target_account_id != "-").then_some(target_account_id.as_str());
            run_auth_start_login(auth_provider, github_domain, target_account_id)
        }
        [group, cmd, auth_provider, device_code] if group == "auth" && cmd == "cancel" => {
            match commands::auth_cancel_login(auth_provider, device_code) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize auth cancel"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "auth_cancel_login_failed",
                    message,
                ))
                .expect("serialize auth cancel error"),
            }
        }
        [group, cmd, auth_provider, device_code, github_domain]
            if group == "auth" && cmd == "poll" =>
        {
            let github_domain = if github_domain == "-" {
                None
            } else {
                Some(github_domain.as_str())
            };
            match commands::auth_poll_for_account(auth_provider, device_code, github_domain) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize auth poll")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("auth_poll_failed", message))
                        .expect("serialize auth poll error")
                }
            }
        }
        [group, cmd, auth_provider] if group == "auth" && cmd == "list" => {
            match commands::auth_list_accounts(auth_provider) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize auth list"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("auth_list_failed", message))
                        .expect("serialize auth list error")
                }
            }
        }
        [group, cmd, auth_provider] if group == "auth" && cmd == "status" => {
            match commands::auth_get_status(auth_provider) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize auth status"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("auth_status_failed", message))
                        .expect("serialize auth status error")
                }
            }
        }
        [group, cmd, auth_provider, account_id] if group == "auth" && cmd == "models" => {
            let account_id = if account_id == "-" {
                None
            } else {
                Some(account_id.as_str())
            };
            match auth_provider.as_str() {
                "codex_oauth" => match commands::fetch_codex_oauth_models(auth_provider, account_id)
                {
                    Ok(value) => {
                        serde_json::to_value(types::ok(value)).expect("serialize auth models")
                    }
                    Err(message) => serde_json::to_value(types::err::<()>(
                        "codex_oauth_models_failed",
                        message,
                    ))
                    .expect("serialize auth models error"),
                },
                "xai_oauth" => match commands::fetch_xai_oauth_models(auth_provider, account_id) {
                    Ok(value) => {
                        serde_json::to_value(types::ok(value)).expect("serialize auth models")
                    }
                    Err(message) => serde_json::to_value(types::err::<()>(
                        "xai_oauth_models_failed",
                        message,
                    ))
                    .expect("serialize auth models error"),
                },
                "github_copilot" => match commands::fetch_copilot_models(auth_provider, account_id)
                {
                    Ok(value) => {
                        serde_json::to_value(types::ok(value)).expect("serialize auth models")
                    }
                    Err(message) => serde_json::to_value(types::err::<()>(
                        "copilot_models_failed",
                        message,
                    ))
                    .expect("serialize auth models error"),
                }
                _ => serde_json::to_value(types::err::<()>(
                    "auth_models_failed",
                    format!("Unsupported auth provider: {auth_provider}"),
                ))
                .expect("serialize auth models error"),
            }
        }
        [group, cmd, auth_provider, account_id] if group == "auth" && cmd == "usage" => {
            let account_id = if account_id == "-" {
                None
            } else {
                Some(account_id.as_str())
            };
            match auth_provider.as_str() {
                "github_copilot" => match commands::fetch_copilot_usage(auth_provider, account_id)
                {
                    Ok(value) => {
                        serde_json::to_value(types::ok(value)).expect("serialize auth usage")
                    }
                    Err(message) => serde_json::to_value(types::err::<()>(
                        "copilot_usage_failed",
                        message,
                    ))
                    .expect("serialize auth usage error"),
                },
                _ => serde_json::to_value(types::err::<()>(
                    "auth_usage_failed",
                    format!("Unsupported auth provider: {auth_provider}"),
                ))
                .expect("serialize auth usage error"),
            }
        }
        [group, cmd, auth_provider, account_id] if group == "auth" && cmd == "quota" => {
            let account_id = if account_id == "-" {
                None
            } else {
                Some(account_id.as_str())
            };
            match auth_provider.as_str() {
                "codex_oauth" => match commands::get_codex_oauth_quota(auth_provider, account_id) {
                    Ok(value) => {
                        serde_json::to_value(types::ok(value)).expect("serialize auth quota")
                    }
                    Err(message) => serde_json::to_value(types::err::<()>(
                        "codex_oauth_quota_failed",
                        message,
                    ))
                    .expect("serialize auth quota error"),
                },
                "xai_oauth" => match commands::get_xai_oauth_quota(auth_provider, account_id) {
                    Ok(value) => {
                        serde_json::to_value(types::ok(value)).expect("serialize auth quota")
                    }
                    Err(message) => serde_json::to_value(types::err::<()>(
                        "xai_oauth_quota_failed",
                        message,
                    ))
                    .expect("serialize auth quota error"),
                },
                _ => serde_json::to_value(types::err::<()>(
                    "auth_quota_failed",
                    format!("Unsupported auth provider: {auth_provider}"),
                ))
                .expect("serialize auth quota error"),
            }
        }
        [group, cmd, tool] if group == "subscription" && cmd == "quota" => {
            match commands::get_subscription_quota(tool) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize subscription quota")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "subscription_quota_failed",
                    message,
                ))
                .expect("serialize subscription quota error"),
            }
        }
        [group, cmd] if group == "opencode" && cmd == "models" => {
            match commands::get_opencode_models() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize OpenCode models")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "opencode_models_failed",
                    message,
                ))
                .expect("serialize OpenCode models error"),
            }
        }
        [group, cmd, auth_provider, account_id] if group == "auth" && cmd == "remove" => {
            match commands::auth_remove_account(auth_provider, account_id) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize auth remove"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("auth_remove_failed", message))
                        .expect("serialize auth remove error")
                }
            }
        }
        [group, cmd, auth_provider, account_id] if group == "auth" && cmd == "set-default" => {
            match commands::auth_set_default_account(auth_provider, account_id) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize auth default")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("auth_set_default_failed", message))
                        .expect("serialize auth default error")
                }
            }
        }
        [group, cmd, auth_provider] if group == "auth" && cmd == "logout" => {
            match commands::auth_logout(auth_provider) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize auth logout"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("auth_logout_failed", message))
                        .expect("serialize auth logout error")
                }
            }
        }
        [group, cmd, settings_json, preserve] if group == "cloud-sync" && cmd == "webdav-test" => {
            match commands::webdav_test_connection(settings_json, preserve) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize webdav test"),
                Err(message) => serde_json::to_value(types::err::<()>("webdav_test_failed", message))
                    .expect("serialize webdav test error"),
            }
        }
        [group, cmd, settings_json, password_touched]
            if group == "cloud-sync" && cmd == "webdav-save" =>
        {
            match commands::webdav_save_settings(settings_json, password_touched) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize webdav save"),
                Err(message) => serde_json::to_value(types::err::<()>("webdav_save_failed", message))
                    .expect("serialize webdav save error"),
            }
        }
        [group, cmd] if group == "cloud-sync" && cmd == "webdav-upload" => {
            match commands::webdav_upload() {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize webdav upload"),
                Err(message) => serde_json::to_value(types::err::<()>("webdav_upload_failed", message))
                    .expect("serialize webdav upload error"),
            }
        }
        [group, cmd] if group == "cloud-sync" && cmd == "webdav-download" => {
            match commands::webdav_download() {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize webdav download"),
                Err(message) => serde_json::to_value(types::err::<()>("webdav_download_failed", message))
                    .expect("serialize webdav download error"),
            }
        }
        [group, cmd] if group == "cloud-sync" && cmd == "webdav-download-preflight" => {
            match commands::webdav_download_preflight() {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize webdav download preflight"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "webdav_download_preflight_failed",
                    message,
                ))
                .expect("serialize webdav download preflight error"),
            }
        }
        [group, cmd, mode] if group == "cloud-sync" && cmd == "webdav-download-mode" => {
            let mode = serde_json::from_str::<crate::remote_restore_preflight::RestoreMode>(
                &format!("\"{mode}\""),
            )
            .unwrap_or(crate::remote_restore_preflight::RestoreMode::Exact);
            match commands::webdav_download_with_mode(mode) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize webdav download with mode"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "webdav_download_failed",
                    message,
                ))
                .expect("serialize webdav download with mode error"),
            }
        }
        [group, cmd] if group == "cloud-sync" && cmd == "webdav-remote-info" => {
            match commands::webdav_fetch_remote_info() {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize webdav remote info"),
                Err(message) => serde_json::to_value(types::err::<()>("webdav_remote_info_failed", message))
                    .expect("serialize webdav remote info error"),
            }
        }
        [group, cmd, settings_json, preserve] if group == "cloud-sync" && cmd == "s3-test" => {
            match commands::s3_test_connection(settings_json, preserve) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize s3 test"),
                Err(message) => serde_json::to_value(types::err::<()>("s3_test_failed", message))
                    .expect("serialize s3 test error"),
            }
        }
        [group, cmd, settings_json, password_touched] if group == "cloud-sync" && cmd == "s3-save" => {
            match commands::s3_save_settings(settings_json, password_touched) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize s3 save"),
                Err(message) => serde_json::to_value(types::err::<()>("s3_save_failed", message))
                    .expect("serialize s3 save error"),
            }
        }
        [group, cmd] if group == "cloud-sync" && cmd == "s3-upload" => {
            match commands::s3_upload() {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize s3 upload"),
                Err(message) => serde_json::to_value(types::err::<()>("s3_upload_failed", message))
                    .expect("serialize s3 upload error"),
            }
        }
        [group, cmd] if group == "cloud-sync" && cmd == "s3-download" => {
            match commands::s3_download() {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize s3 download"),
                Err(message) => serde_json::to_value(types::err::<()>("s3_download_failed", message))
                    .expect("serialize s3 download error"),
            }
        }
        [group, cmd] if group == "cloud-sync" && cmd == "s3-download-preflight" => {
            match commands::s3_download_preflight() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize s3 download preflight")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "s3_download_preflight_failed",
                    message,
                ))
                .expect("serialize s3 download preflight error"),
            }
        }
        [group, cmd, mode] if group == "cloud-sync" && cmd == "s3-download-mode" => {
            let mode = serde_json::from_str::<crate::remote_restore_preflight::RestoreMode>(
                &format!("\"{mode}\""),
            )
            .unwrap_or(crate::remote_restore_preflight::RestoreMode::Exact);
            match commands::s3_download_with_mode(mode) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize s3 download with mode")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("s3_download_failed", message))
                        .expect("serialize s3 download with mode error")
                }
            }
        }
        [group, cmd] if group == "cloud-sync" && cmd == "s3-remote-info" => {
            match commands::s3_fetch_remote_info() {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize s3 remote info"),
                Err(message) => serde_json::to_value(types::err::<()>("s3_remote_info_failed", message))
                    .expect("serialize s3 remote info error"),
            }
        }
        [group, cmd] if group == "settings" && cmd == "log-config" => {
            match commands::get_log_config() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize log config")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("log_config_failed", message))
                        .expect("serialize log config error")
                }
            }
        }
        [group, cmd, config_json] if group == "settings" && cmd == "set-log-config" => {
            match commands::save_log_config(config_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize log config save")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("log_config_failed", message))
                        .expect("serialize log config save error")
                }
            }
        }
        [group, cmd, target] if group == "skills" && cmd == "migrate-storage" => {
            match commands::migrate_skill_storage(target) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize skill migration")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("skill_migration_failed", message))
                        .expect("serialize skill migration error")
                }
            }
        }
        [group, cmd, official] if group == "plugin" && cmd == "apply-claude" => {
            match commands::apply_claude_plugin_config(official) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize plugin apply")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("plugin_apply_failed", message))
                        .expect("serialize plugin apply error")
                }
            }
        }
        [group, cmd, enabled] if group == "plugin" && cmd == "onboarding-skip" => {
            match commands::set_claude_onboarding_skip(enabled) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize plugin onboarding")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("plugin_onboarding_failed", message))
                        .expect("serialize plugin onboarding error")
                }
            }
        }
        [group, cmd, app, updates_json] if group == "providers" && cmd == "sort" => {
            match app.parse() {
                Ok(app_type) => match commands::sort_providers(app_type, updates_json) {
                    Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize sort"),
                    Err(message) => {
                        serde_json::to_value(types::err::<()>("providers_sort_failed", message))
                            .expect("serialize provider sort error")
                    }
                },
                Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                    .expect("serialize invalid app error"),
            }
        }
        [group, cmd] if group == "universal-providers" && cmd == "list" => {
            match commands::list_universal_providers() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize universal providers")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "universal_providers_list_failed",
                    message,
                ))
                .expect("serialize universal provider error"),
            }
        }
        [group, cmd, id] if group == "universal-providers" && cmd == "get" => {
            match commands::get_universal_provider(id) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize universal provider"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "universal_providers_get_failed",
                    message,
                ))
                .expect("serialize universal provider error"),
            }
        }
        [group, cmd, provider_json] if group == "universal-providers" && cmd == "upsert" => {
            match commands::upsert_universal_provider(provider_json) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize universal provider upsert"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "universal_providers_upsert_failed",
                    message,
                ))
                .expect("serialize universal provider upsert error"),
            }
        }
        [group, cmd, id] if group == "universal-providers" && cmd == "delete" => {
            match commands::delete_universal_provider(id) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize universal provider delete"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "universal_providers_delete_failed",
                    message,
                ))
                .expect("serialize universal provider delete error"),
            }
        }
        [group, cmd, id] if group == "universal-providers" && cmd == "sync" => {
            match commands::sync_universal_provider(id) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize universal provider sync"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "universal_providers_sync_failed",
                    message,
                ))
                .expect("serialize universal provider sync error"),
            }
        }
        [group, cmd] if group == "routing-config" && cmd == "global" => {
            match commands::get_routing_global_config() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize routing global config")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("routing_global_get_failed", message))
                        .expect("serialize routing global config error")
                }
            }
        }
        [group, cmd, config_json] if group == "routing-config" && cmd == "set-global" => {
            match commands::update_routing_global_config(config_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize routing global update")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("routing_global_set_failed", message))
                        .expect("serialize routing global update error")
                }
            }
        }
        [group, cmd, app_type] if group == "routing-config" && cmd == "app" => {
            match commands::get_routing_app_config(app_type) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize routing app config")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("routing_app_get_failed", message))
                        .expect("serialize routing app config error")
                }
            }
        }
        [group, cmd, app_type] if group == "routing-config" && cmd == "app-preflight" => {
            match commands::preflight_routing_app(app_type) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize routing app preflight"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_app_preflight_failed",
                    message,
                ))
                .expect("serialize routing app preflight error"),
            }
        }
        [group, cmd, app_type] if group == "routing-config" && cmd == "default-cost-multiplier" => {
            match commands::get_default_cost_multiplier(app_type) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize default cost multiplier"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_default_cost_multiplier_get_failed",
                    message,
                ))
                .expect("serialize default cost multiplier error"),
            }
        }
        [group, cmd, app_type, value]
            if group == "routing-config" && cmd == "set-default-cost-multiplier" =>
        {
            match commands::set_default_cost_multiplier(app_type, value) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize default cost multiplier update"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_default_cost_multiplier_set_failed",
                    message,
                ))
                .expect("serialize default cost multiplier update error"),
            }
        }
        [group, cmd, app_type] if group == "routing-config" && cmd == "pricing-model-source" => {
            match commands::get_pricing_model_source(app_type) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize pricing model source"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_pricing_model_source_get_failed",
                    message,
                ))
                .expect("serialize pricing model source error"),
            }
        }
        [group, cmd, app_type, value]
            if group == "routing-config" && cmd == "set-pricing-model-source" =>
        {
            match commands::set_pricing_model_source(app_type, value) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize pricing model source update"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_pricing_model_source_set_failed",
                    message,
                ))
                .expect("serialize pricing model source update error"),
            }
        }
        [group, cmd, app_type] if group == "routing-config" && cmd == "failover-queue" => {
            match commands::get_routing_failover_queue(app_type) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize failover queue")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("routing_failover_queue_failed", message))
                        .expect("serialize failover queue error")
                }
            }
        }
        [group, cmd, app_type]
            if group == "routing-config" && cmd == "available-failover-providers" =>
        {
            match commands::get_routing_available_failover_providers(app_type) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize available failover providers"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_available_failover_providers_failed",
                    message,
                ))
                .expect("serialize available failover providers error"),
            }
        }
        [group, cmd, app_type, provider_id]
            if group == "routing-config" && cmd == "add-failover-provider" =>
        {
            match commands::add_routing_failover_queue(app_type, provider_id) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize failover queue add"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_failover_queue_add_failed",
                    message,
                ))
                .expect("serialize failover queue add error"),
            }
        }
        [group, cmd, app_type, provider_id]
            if group == "routing-config" && cmd == "remove-failover-provider" =>
        {
            match commands::remove_routing_failover_queue(app_type, provider_id) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize failover queue remove"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_failover_queue_remove_failed",
                    message,
                ))
                .expect("serialize failover queue remove error"),
            }
        }
        [group, cmd, app_type] if group == "routing-config" && cmd == "auto-failover" => {
            match commands::get_routing_auto_failover_enabled(app_type) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize auto failover")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("routing_auto_failover_failed", message))
                        .expect("serialize auto failover error")
                }
            }
        }
        [group, cmd, app_type, enabled]
            if group == "routing-config" && cmd == "set-auto-failover" =>
        {
            match parse_bool_arg(enabled)
                .and_then(|value| commands::set_routing_auto_failover_enabled(app_type, value))
            {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize auto failover set"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_auto_failover_set_failed",
                    message,
                ))
                .expect("serialize auto failover set error"),
            }
        }
        [group, cmd, config_json] if group == "routing-config" && cmd == "set-app" => {
            match commands::update_routing_app_config(config_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize routing app update")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("routing_app_set_failed", message))
                        .expect("serialize routing app update error")
                }
            }
        }
        [group, cmd, app_type, provider_id]
            if group == "routing-config" && cmd == "provider-health" =>
        {
            match commands::get_routing_provider_health(app_type, provider_id) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize provider health")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("routing_provider_health_failed", message))
                        .expect("serialize provider health error")
                }
            }
        }
        [group, cmd, app_type, provider_id]
            if group == "routing-config" && cmd == "reset-circuit-breaker" =>
        {
            match commands::reset_routing_circuit_breaker(app_type, provider_id) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize circuit breaker reset")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_circuit_breaker_reset_failed",
                    message,
                ))
                .expect("serialize circuit breaker reset error"),
            }
        }
        [group, cmd] if group == "routing-config" && cmd == "circuit-breaker" => {
            match commands::get_routing_circuit_breaker_config() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize circuit breaker config")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_circuit_breaker_get_failed",
                    message,
                ))
                .expect("serialize circuit breaker config error"),
            }
        }
        [group, cmd, config_json] if group == "routing-config" && cmd == "set-circuit-breaker" => {
            match commands::update_routing_circuit_breaker_config(config_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize circuit breaker update")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_circuit_breaker_set_failed",
                    message,
                ))
                .expect("serialize circuit breaker update error"),
            }
        }
        [group, cmd, app_type, provider_id]
            if group == "routing-config" && cmd == "circuit-breaker-stats" =>
        {
            match commands::get_routing_circuit_breaker_stats(app_type, provider_id) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize circuit breaker stats")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_circuit_breaker_stats_failed",
                    message,
                ))
                .expect("serialize circuit breaker stats error"),
            }
        }
        [group, cmd] if group == "routing-config" && cmd == "rectifier" => {
            match commands::get_routing_rectifier_config() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize rectifier config")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("routing_rectifier_get_failed", message))
                        .expect("serialize rectifier config error")
                }
            }
        }
        [group, cmd, config_json] if group == "routing-config" && cmd == "set-rectifier" => {
            match commands::set_routing_rectifier_config(config_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize rectifier update")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("routing_rectifier_set_failed", message))
                        .expect("serialize rectifier update error")
                }
            }
        }
        [group, cmd] if group == "routing-config" && cmd == "optimizer" => {
            match commands::get_routing_optimizer_config() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize optimizer config")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("routing_optimizer_get_failed", message))
                        .expect("serialize optimizer config error")
                }
            }
        }
        [group, cmd, config_json] if group == "routing-config" && cmd == "set-optimizer" => {
            match commands::set_routing_optimizer_config(config_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize optimizer update")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("routing_optimizer_set_failed", message))
                        .expect("serialize optimizer update error")
                }
            }
        }
        [group, cmd] if group == "routing-config" && cmd == "global-outbound" => {
            match commands::get_routing_global_outbound_proxy() {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize outbound proxy config"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_global_outbound_get_failed",
                    message,
                ))
                .expect("serialize outbound proxy config error"),
            }
        }
        [group, cmd, url] if group == "routing-config" && cmd == "set-global-outbound" => {
            match commands::set_routing_global_outbound_proxy(url) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize outbound proxy update"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_global_outbound_set_failed",
                    message,
                ))
                .expect("serialize outbound proxy update error"),
            }
        }
        [group, cmd] if group == "routing-runtime" && cmd == "status" => {
            match commands::routing_runtime_status() {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize routing runtime status"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_runtime_status_failed",
                    message,
                ))
                .expect("serialize routing runtime status error"),
            }
        }
        [group, cmd] if group == "routing-runtime" && cmd == "start" => {
            match commands::routing_runtime_start() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize routing runtime start")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_runtime_start_failed",
                    message,
                ))
                .expect("serialize routing runtime start error"),
            }
        }
        [group, cmd] if group == "routing-runtime" && cmd == "stop" => {
            match commands::routing_runtime_stop() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize routing runtime stop")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_runtime_stop_failed",
                    message,
                ))
                .expect("serialize routing runtime stop error"),
            }
        }
        [group, cmd] if group == "routing-runtime" && cmd == "daemon-status" => {
            match commands::routing_runtime_daemon_status() {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize routing daemon status"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_daemon_status_failed",
                    message,
                ))
                .expect("serialize routing daemon status error"),
            }
        }
        [group, cmd] if group == "routing-runtime" && cmd == "daemon-start" => {
            match commands::routing_runtime_daemon_start() {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize routing daemon start"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_daemon_start_failed",
                    message,
                ))
                .expect("serialize routing daemon start error"),
            }
        }
        [group, cmd] if group == "routing-runtime" && cmd == "daemon-stop" => {
            match commands::routing_runtime_daemon_stop() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize routing daemon stop")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_daemon_stop_failed",
                    message,
                ))
                .expect("serialize routing daemon stop error"),
            }
        }
        [group, cmd] if group == "routing-runtime" && cmd == "daemon-run" => {
            match commands::routing_runtime_daemon_run() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize routing daemon run")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "routing_daemon_run_failed",
                    message,
                ))
                .expect("serialize routing daemon run error"),
            }
        }
        [group, cmd] if group == "sessions" && cmd == "list" => match commands::list_sessions() {
            Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize sessions"),
            Err(message) => serde_json::to_value(types::err::<()>("sessions_list_failed", message))
                .expect("serialize sessions error"),
        },
        [group, cmd, provider_id, source_path] if group == "sessions" && cmd == "messages" => {
            match commands::session_messages(provider_id, source_path) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize session messages")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "sessions_messages_failed",
                    message,
                ))
                .expect("serialize session messages error"),
            }
        }
        [group, cmd, provider_id, session_id, source_path]
            if group == "sessions" && cmd == "delete" =>
        {
            match commands::delete_session(provider_id, session_id, source_path) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize session delete")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "sessions_delete_failed",
                    message,
                ))
                .expect("serialize session delete error"),
            }
        }
        [group, cmd, items_json] if group == "sessions" && cmd == "delete-many" => {
            match commands::delete_sessions(items_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize session delete many")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "sessions_delete_many_failed",
                    message,
                ))
                .expect("serialize session delete many error"),
            }
        }
        [group, scope, cmd, kind] if group == "hermes" && scope == "memory" && cmd == "get" => {
            match commands::get_hermes_memory(kind) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize hermes memory")
                }
                Err(message) => serde_json::to_value(types::err::<()>(
                    "hermes_memory_get_failed",
                    message,
                ))
                .expect("serialize hermes memory error"),
            }
        }
        [group, scope, cmd, kind, content]
            if group == "hermes" && scope == "memory" && cmd == "set" =>
        {
            match commands::set_hermes_memory(kind, content) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize hermes memory write"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "hermes_memory_set_failed",
                    message,
                ))
                .expect("serialize hermes memory write error"),
            }
        }
        [group, scope, cmd] if group == "hermes" && scope == "memory" && cmd == "limits" => {
            match commands::get_hermes_memory_limits() {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize hermes memory limits"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "hermes_memory_limits_failed",
                    message,
                ))
                .expect("serialize hermes memory limits error"),
            }
        }
        [group, scope, cmd] if group == "hermes" && scope == "model" && cmd == "get" => {
            match commands::get_hermes_model_config() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize hermes model")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("hermes_model_get_failed", message))
                        .expect("serialize hermes model error")
                }
            }
        }
        [group, scope, cmd, kind, enabled]
            if group == "hermes" && scope == "memory" && cmd == "enabled" =>
        {
            let enabled = enabled == "true";
            match commands::set_hermes_memory_enabled(kind, enabled) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize hermes memory enabled"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "hermes_memory_enabled_failed",
                    message,
                ))
                .expect("serialize hermes memory enabled error"),
            }
        }
        [group, cmd] if group == "openclaw" && cmd == "get-default-model" => {
            match commands::get_openclaw_default_model() {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize openclaw default model"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "openclaw_get_default_model_failed",
                    message,
                ))
                .expect("serialize openclaw default model error"),
            }
        }
        [group, cmd, model_json] if group == "openclaw" && cmd == "set-default-model" => {
            match commands::set_openclaw_default_model(model_json) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize openclaw default model"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "openclaw_set_default_model_failed",
                    message,
                ))
                .expect("serialize openclaw default model error"),
            }
        }
        [group, cmd] if group == "openclaw" && cmd == "get-env" => {
            match commands::get_openclaw_env() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize openclaw env")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("openclaw_get_env_failed", message))
                        .expect("serialize openclaw env error")
                }
            }
        }
        [group, cmd, env_json] if group == "openclaw" && cmd == "set-env" => {
            match commands::set_openclaw_env(env_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize openclaw env")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("openclaw_set_env_failed", message))
                        .expect("serialize openclaw env error")
                }
            }
        }
        [group, cmd] if group == "openclaw" && cmd == "get-tools" => {
            match commands::get_openclaw_tools() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize openclaw tools")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("openclaw_get_tools_failed", message))
                        .expect("serialize openclaw tools error")
                }
            }
        }
        [group, cmd, tools_json] if group == "openclaw" && cmd == "set-tools" => {
            match commands::set_openclaw_tools(tools_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize openclaw tools")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("openclaw_set_tools_failed", message))
                        .expect("serialize openclaw tools error")
                }
            }
        }
        [group, cmd] if group == "openclaw" && cmd == "get-agents-defaults" => {
            match commands::get_openclaw_agents_defaults() {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize openclaw agents defaults"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "openclaw_get_agents_defaults_failed",
                    message,
                ))
                .expect("serialize openclaw agents defaults error"),
            }
        }
        [group, cmd, defaults_json] if group == "openclaw" && cmd == "set-agents-defaults" => {
            match commands::set_openclaw_agents_defaults(defaults_json) {
                Ok(value) => serde_json::to_value(types::ok(value))
                    .expect("serialize openclaw agents defaults"),
                Err(message) => serde_json::to_value(types::err::<()>(
                    "openclaw_set_agents_defaults_failed",
                    message,
                ))
                .expect("serialize openclaw agents defaults error"),
            }
        }
        [group, cmd] if group == "openclaw" && cmd == "scan-health" => {
            match commands::scan_openclaw_health() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize openclaw health")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("openclaw_scan_health_failed", message))
                        .expect("serialize openclaw health error")
                }
            }
        }
        [group, cmd] if group == "mcp" && cmd == "list" => match commands::list_mcp_servers() {
            Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize mcp list"),
            Err(message) => serde_json::to_value(types::err::<()>("mcp_list_failed", message))
                .expect("serialize mcp list error"),
        },
        [group, cmd, server_json] if group == "mcp" && cmd == "upsert" => {
            match commands::upsert_mcp_server(server_json) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize mcp upsert"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("mcp_upsert_failed", message))
                        .expect("serialize mcp upsert error")
                }
            }
        }
        [group, cmd, id] if group == "mcp" && cmd == "delete" => {
            match commands::delete_mcp_server(id) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize mcp delete"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("mcp_delete_failed", message))
                        .expect("serialize mcp delete error")
                }
            }
        }
        [group, cmd, server_id, app, enabled] if group == "mcp" && cmd == "toggle" => {
            match app.parse() {
                Ok(app_type) => {
                    let enabled = enabled == "true";
                    match commands::toggle_mcp_app(server_id, app_type, enabled) {
                        Ok(value) => {
                            serde_json::to_value(types::ok(value)).expect("serialize mcp toggle")
                        }
                        Err(message) => {
                            serde_json::to_value(types::err::<()>("mcp_toggle_failed", message))
                                .expect("serialize mcp toggle error")
                        }
                    }
                }
                Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                    .expect("serialize invalid app error"),
            }
        }
        [group, cmd] if group == "mcp" && cmd == "import" => {
            match commands::import_mcp_from_apps() {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize mcp import"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("mcp_import_failed", message))
                        .expect("serialize mcp import error")
                }
            }
        }
        [group, cmd, app] if group == "prompts" && cmd == "list" => match app.parse() {
            Ok(app_type) => match commands::list_prompts(app_type) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize prompts"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("prompts_list_failed", message))
                        .expect("serialize prompts error")
                }
            },
            Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                .expect("serialize invalid app error"),
        },
        [group, cmd, app, id, prompt_json] if group == "prompts" && cmd == "upsert" => {
            match app.parse() {
                Ok(app_type) => match commands::upsert_prompt(app_type, id, prompt_json) {
                    Ok(value) => {
                        serde_json::to_value(types::ok(value)).expect("serialize prompt upsert")
                    }
                    Err(message) => {
                        serde_json::to_value(types::err::<()>("prompt_upsert_failed", message))
                            .expect("serialize prompt upsert error")
                    }
                },
                Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                    .expect("serialize invalid app error"),
            }
        }
        [group, cmd, app, id] if group == "prompts" && cmd == "delete" => match app.parse() {
            Ok(app_type) => match commands::delete_prompt(app_type, id) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize delete"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("prompt_delete_failed", message))
                        .expect("serialize prompt delete error")
                }
            },
            Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                .expect("serialize invalid app error"),
        },
        [group, cmd, app, id] if group == "prompts" && cmd == "enable" => match app.parse() {
            Ok(app_type) => match commands::enable_prompt(app_type, id) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize enable"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("prompt_enable_failed", message))
                        .expect("serialize prompt enable error")
                }
            },
            Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                .expect("serialize invalid app error"),
        },
        [group, cmd, app] if group == "prompts" && cmd == "import" => match app.parse() {
            Ok(app_type) => match commands::import_prompt_from_file(app_type) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize import"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("prompt_import_failed", message))
                        .expect("serialize prompt import error")
                }
            },
            Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                .expect("serialize invalid app error"),
        },
        [group, cmd, app] if group == "prompts" && cmd == "current" => match app.parse() {
            Ok(app_type) => match commands::current_prompt_file_content(app_type) {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize current"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("prompt_current_failed", message))
                        .expect("serialize prompt current error")
                }
            },
            Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                .expect("serialize invalid app error"),
        },
        [group, cmd] if group == "skills" && cmd == "installed" => {
            match commands::list_installed_skills() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize skills installed")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("skills_installed_failed", message))
                        .expect("serialize skills installed error")
                }
            }
        }
        [group, cmd] if group == "skills" && cmd == "backups" => {
            match commands::list_skill_backups() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize skill backups")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("skill_backups_failed", message))
                        .expect("serialize skill backups error")
                }
            }
        }
        [group, cmd, backup_id] if group == "skills" && cmd == "delete-backup" => {
            match commands::delete_skill_backup(backup_id) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize delete backup")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("skill_delete_backup_failed", message))
                        .expect("serialize delete backup error")
                }
            }
        }
        [group, cmd, skill_json, current_app] if group == "skills" && cmd == "install" => {
            match current_app.parse() {
                Ok(app_type) => match commands::install_skill_unified(skill_json, app_type) {
                    Ok(value) => {
                        serde_json::to_value(types::ok(value)).expect("serialize skill install")
                    }
                    Err(message) => {
                        serde_json::to_value(types::err::<()>("skill_install_failed", message))
                            .expect("serialize skill install error")
                    }
                },
                Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                    .expect("serialize invalid app error"),
            }
        }
        [group, cmd, id] if group == "skills" && cmd == "uninstall" => {
            match commands::uninstall_skill_unified(id) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize skill uninstall")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("skill_uninstall_failed", message))
                        .expect("serialize skill uninstall error")
                }
            }
        }
        [group, cmd, backup_id, current_app] if group == "skills" && cmd == "restore" => {
            match current_app.parse() {
                Ok(app_type) => match commands::restore_skill_backup(backup_id, app_type) {
                    Ok(value) => {
                        serde_json::to_value(types::ok(value)).expect("serialize skill restore")
                    }
                    Err(message) => {
                        serde_json::to_value(types::err::<()>("skill_restore_failed", message))
                            .expect("serialize skill restore error")
                    }
                },
                Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                    .expect("serialize invalid app error"),
            }
        }
        [group, cmd, id, app, enabled] if group == "skills" && cmd == "toggle" => {
            match app.parse() {
                Ok(app_type) => {
                    let enabled = enabled == "true";
                    match commands::toggle_skill_app(id, app_type, enabled) {
                        Ok(value) => {
                            serde_json::to_value(types::ok(value)).expect("serialize skill toggle")
                        }
                        Err(message) => {
                            serde_json::to_value(types::err::<()>("skill_toggle_failed", message))
                                .expect("serialize skill toggle error")
                        }
                    }
                }
                Err(err) => serde_json::to_value(types::err::<()>("invalid_app", err.to_string()))
                    .expect("serialize invalid app error"),
            }
        }
        [group, cmd] if group == "skills" && cmd == "scan-unmanaged" => {
            match commands::scan_unmanaged_skills() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize unmanaged skills")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("skill_scan_failed", message))
                        .expect("serialize unmanaged skills error")
                }
            }
        }
        [group, cmd, imports_json] if group == "skills" && cmd == "import" => {
            match commands::import_skills_from_apps(imports_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize skill import")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("skill_import_failed", message))
                        .expect("serialize skill import error")
                }
            }
        }
        [group, cmd] if group == "skills" && cmd == "discover" => {
            match commands::discover_available_skills() {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize skill discover")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("skill_discover_failed", message))
                        .expect("serialize skill discover error")
                }
            }
        }
        [group, cmd] if group == "skills" && cmd == "missing" => {
            match commands::list_missing_skills() {
                Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize missing skills"),
                Err(message) => {
                    serde_json::to_value(types::err::<()>("skill_missing_failed", message))
                        .expect("serialize missing skills error")
                }
            }
        }
        [group, cmd, ids_json] if group == "skills" && cmd == "remove-missing" => {
            match commands::remove_missing_skills(ids_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize removed missing skills")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("skill_remove_missing_failed", message))
                        .expect("serialize remove missing skills error")
                }
            }
        }
        [group, cmd, ids_json] if group == "skills" && cmd == "check-updates" => {
            match commands::check_skill_updates(Some(ids_json)) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize skill updates")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("skill_check_updates_failed", message))
                        .expect("serialize skill updates error")
                }
            }
        }
        [group, cmd] if group == "skills" && cmd == "check-updates" => {
            match commands::check_skill_updates(None) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize skill updates")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("skill_check_updates_failed", message))
                        .expect("serialize skill updates error")
                }
            }
        }
        [group, cmd, id] if group == "skills" && cmd == "update" => {
            match commands::update_skill(id) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize skill update")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("skill_update_failed", message))
                        .expect("serialize skill update error")
                }
            }
        }
        [group, cmd] if group == "skills" && cmd == "repos" => match commands::list_skill_repos() {
            Ok(value) => serde_json::to_value(types::ok(value)).expect("serialize skill repos"),
            Err(message) => serde_json::to_value(types::err::<()>("skill_repos_failed", message))
                .expect("serialize skill repos error"),
        },
        [group, cmd, repo_json] if group == "skills" && cmd == "add-repo" => {
            match commands::add_skill_repo(repo_json) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize skill add repo")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("skill_add_repo_failed", message))
                        .expect("serialize skill add repo error")
                }
            }
        }
        [group, cmd, owner, name] if group == "skills" && cmd == "remove-repo" => {
            match commands::remove_skill_repo(owner, name) {
                Ok(value) => {
                    serde_json::to_value(types::ok(value)).expect("serialize skill remove repo")
                }
                Err(message) => {
                    serde_json::to_value(types::err::<()>("skill_remove_repo_failed", message))
                        .expect("serialize skill remove repo error")
                }
            }
        }
        _ => serde_json::to_value(types::err::<()>(
            "unsupported_command",
            "Supported commands: status, providers, profiles, config, universal-providers, routing-config, routing-runtime, routing-runtime daemon-start/status/stop/run, app-mode, sessions, hermes, openclaw, mcp, prompts, skills, import-export, cloud-sync, tools, settings, plugin, connectivity-check, usage, auth",
        ))
        .expect("serialize error response"),
    }
}
