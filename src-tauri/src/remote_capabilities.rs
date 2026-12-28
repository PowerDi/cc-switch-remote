pub const PROVIDER_MODEL_FETCH_DRAFT_CAPABILITY: &str = "provider-model-fetch-draft";
pub const SKILLS_MISSING_CAPABILITY: &str = "skills-missing";
pub const SKILLS_SELECTED_UPDATE_CAPABILITY: &str = "skills-selected-update";

pub const REMOTE_HELPER_CAPABILITIES: &[&str] = &[
    "providers",
    // Parity through shared native provider, tool, MCP, prompt, skill and session services.
    "omp",
    "pi-native-state",
    "opencode-default-model",
    "usage-first-date",
    // v4 editor projection: helper `providers editor-view` / `add-editor` /
    // `update-editor` reuse the desktop EditorSave path (redacted view,
    // restored base, row rollback when the live write fails).
    "provider-editor",
    // Remote-adapted: custom configuration only, with no account or routing controls.
    "provider-config-v4",
    "profiles",
    // The legacy TOML patch command was retired upstream.
    "omo",
    "provider-official-seed",
    "provider-model-fetch",
    PROVIDER_MODEL_FETCH_DRAFT_CAPABILITY,
    "opencode-runtime-models",
    "universal-providers",
    "routing-config",
    #[cfg(feature = "proxy-runtime")]
    "routing-runtime",
    #[cfg(feature = "proxy-runtime")]
    "routing-daemon",
    // App-page mode row (direct / route / stack): helper `app-mode` reuses the same
    // mode::controller logic the desktop app uses.
    #[cfg(feature = "proxy-runtime")]
    "app-mode",
    "openclaw",
    "mcp",
    "prompts",
    "skills",
    SKILLS_MISSING_CAPABILITY,
    SKILLS_SELECTED_UPDATE_CAPABILITY,
    "sessions",
    "hermes-memory",
    "import-export",
    "restore-preflight",
    "cloud-sync",
    "tools",
    // Reachability-only checks replace the retired real-model test/settings API.
    "connectivity-check",
    "usage",
    "usage-manual-session-sync",
    "usage-model-pricing-sync",
    "auth",
    "auth-targeted-relogin",
    "auth-cancel-login",
    "codex-config-only",
    "settings",
    "settings-app-config-dir",
    "plugin",
    "session",
];

pub const REMOTE_HELPER_REQUIRED_CAPABILITIES: &[&str] = &["providers"];

pub fn remote_helper_capabilities() -> Vec<String> {
    REMOTE_HELPER_CAPABILITIES
        .iter()
        .map(|capability| (*capability).to_string())
        .collect()
}
