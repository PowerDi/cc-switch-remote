# Remote Feature Parity Matrix

This document tracks how remote management maps to the local CC Switch feature set. Remote features must stay target-aware: local state is not the source of truth for a remote host, and unsupported local-only features should be hidden, disabled, or documented instead of exposed as broken controls.

## v4.0.52 integration scope

The baseline is the published v4.0.52 tag at 74136b06f. The Remote package version is 4.0.52-remote.1. No post-tag commits were selected.

| Workflow | Remote support | Behavior |
| --- | --- | --- |
| Established provider editing, prompts, MCP and installed skills | Parity for supported apps | Target-specific queries and helper commands read and write the selected server. OMP requires the advertised capability. |
| Account subtitles and quotas, tool installation and updates | Remote-adapted | Connection changes reset cached data. Tool retries and installation reports are scoped to the target. Desktop uninstall, WSL shell overrides and local progress events stay local. |
| Skill repository management | Remote-adapted | Both paths validate repository coordinates. Remote discovery refreshes the server list. Repository tokens, ZIP installation, skills.sh and desktop resync are local-only. |
| Cloud sync | Remote-adapted | The host retains existing WebDAV and S3 encryption keys. The desktop cannot edit host keys or authorize an unencrypted replacement on the host. |
| Custom provider configurations for Claude Desktop, Kimi Code, Antigravity, DeepSeek Harness, Copilot CLI, WorkBuddy, CodeBuddy, ZCode and Qoder CLI | Remote-adapted | The Apps page and sidebar require the helper capability `provider-config-v4`. Shared provider dialogs load, create, edit and reread the selected host's custom configurations. Native keys, masked secrets and remote-only caches are preserved. No routing, account operations, imports, tool lifecycle, usage queries or terminal controls are offered for these nine apps. |
| Plugin management, MCP connectivity checks, session content indexing | Local-only | The desktop owns these operations. Remote session listing and deletion still use the helper. |

Migration tests use disposable homes. The helper routing database bypasses per-connection caches so changes committed on another connection are visible to the running service. Live SSH performance and an installed-client upgrade are still unverified.

## Distribution scope

Starting with `remote-v4.0.21-r1`, the user-approved distribution is Windows x64 and Linux x86_64/arm64 desktop packages, with Linux x86_64/arm64 Helper packages only. Current and future macOS packages are discontinued; historical desktop assets and existing remote macOS SSH/service code are retained. Feature parity below describes behavior, not a promise of a macOS release artifact.

## Status Terms

- `parity`: remote uses the same user workflow and shared target-aware logic as local.
- `remote-adapted`: remote intentionally differs because the action runs on another host or depends on SSH/helper state.
- `local-only`: feature is tied to the desktop app or the local OS session and should not be remote-managed without a separate design.
- `next`: useful remote capability that is not complete enough to call parity.

## Settings Modules

| Local module | Remote module | Status | Notes |
| --- | --- | --- | --- |
| General: main page app visibility | General | parity | Saved in the selected remote host settings. |
| General: Skills storage location | General | parity | Uses remote helper migration command. |
| General: Skills sync method | General | parity | Saved in remote settings. |
| General: Codex app enhancements | General | parity | Saved in remote settings and applied on the remote host. |
| General: window behavior Claude plugin options | General | remote-adapted | Applies remote Claude Code plugin config and onboarding skip through helper commands. |
| General: language, theme | none | local-only | These control the desktop UI only. |
| General: preferred terminal | none | local-only | Terminal launch is local desktop behavior. |
| Routing: runtime start/stop | Routing | parity | Remote runtime is started/stopped through helper session commands. |
| Routing: app routing toggles | Routing and home page | parity | Uses remote target app routing config; enabling a home-page app route starts the remote routing runtime first when needed. |
| Routing: show route/failover on home page | Routing | parity | Uses remote-specific setting keys so local and remote homepage controls stay independent. |
| Routing: failover queue | Routing | parity | Queue actions run against remote routing state. |
| Routing: automatic failover | Routing | parity | Uses remote provider health and circuit breaker commands. |
| Routing: rectifier and optimizer | Routing | parity | Uses target-aware rectifier panel and remote commands. |
| Routing: global outbound proxy | Routing | remote-adapted | Configures the remote host outbound proxy, not the desktop network proxy. |
| Auth: managed accounts | Auth | parity | AuthCenterPanel is target-aware and calls remote helper auth commands. |
| Advanced: config directories | Advanced | remote-adapted | Tool config dirs are remote settings; CC Switch app config dir requires helper `settings-app-config-dir`. |
| Advanced: import/export | Advanced | parity | Imports/exports the selected remote host state. |
| Advanced: backup and restore | Advanced | parity | Backup list and restore actions target the remote host database. |
| Advanced: WebDAV/S3 cloud sync | Advanced | parity | Sync actions target the remote host state and settings. |
| Advanced: model test config | Advanced | parity | Stream check config and checks are target-aware. |
| Advanced: log config | Advanced | parity | Reads/writes remote log settings through helper settings commands. |
| Usage statistics | Usage | parity | Summary, trends, logs, pricing, and sync actions are target-aware. |
| About: app release/update | local About | local-only | Desktop app update belongs to the local application. The update badge opens the local About settings even when the active management target is remote. |
| About: install conflict diagnostics | Remote | remote-adapted | Remote environment diagnostics live in the Remote tab. |

## Provider form account management audit (2026-11-26)

Compared with fork `main` at `e9819449` (upstream v4.0.21 baseline):

- **Parity, fixed:** Add/Edit Provider → `AuthSettingsPanel` → `AuthCenterPanel` now carries the selected management target. Closing the nested panel retains the provider form; existing form validation, save behavior, and reopen cleanup remain shared with local mode. The newer `AuthCenterTarget` type, including Kimi, is preserved.
- **Parity, retained:** `useManagedAccountUsers` already routes queries by target and disables remote Claude Desktop/Antigravity queries. Its main-branch implementation and regression tests are retained.
- **Parity, fixed:** Copilot/xAI account rows pass the target through `AccountQuota` into the existing quota hooks. Those hooks keep target-specific cache keys and refresh behavior. Copilot uses `copilotGetUsageForTarget` → `remoteApi.fetchCopilotUsage`; xAI uses `subscriptionApi.getXaiOauthQuota` → `remoteApi.getXaiOauthQuota`. Both pass the selected profile, account ID, and connection secret. Local mode retains its original quota commands. Desktop quota display preferences remain presentation-only.
- **Remote-adapted, retained:** `useManagedAuth` checks Helper health and the `auth` capability before loading accounts or enabling authentication. Authentication mutations, validation, target-specific invalidation, and localized errors reuse the existing hook and adapters. This change does not modify Rust services, Helper commands, or session failure handling.
- **Local-only, retained:** Claude official, Kimi, and Antigravity account sections remain hidden on remote targets. Remote account management uses the existing supported Copilot/Codex/xAI sections.
- **Regression coverage:** Add/Edit dialog tests exercise opening and returning; `AuthSettingsPanel.test.tsx` checks target propagation and local-only visibility; `ManagedAccountQuota.target.test.tsx` exercises the real account-row → quota-hook → API chain, remote refresh, absence of local commands, local behavior, and unsupported auth. Live SSH/OAuth flows are outside this focused regression run.

## Provider model form audit

- **Parity:** The shared Add/Edit Provider forms use the current endpoint, key and request options for model discovery. Local discovery still invokes `fetch_models_for_config`; managed-account model discovery stays on its existing target-aware APIs. Results are form state, not a persisted key/model-list cache. OpenCode/MCode, OpenClaw and Hermes invalidate in-flight results, errors and loading completion when the endpoint, credentials, provider or SSH connection changes, or the form closes. Recreating an equivalent target object does not invalidate a request. Metadata fill still fills missing model fields rather than replacing limits the user set.
- **Remote-adapted:** `fetchModelsForProviderConfig` routes to `remoteApi.fetchModelsForProvider` with the selected SSH profile and connection secret. OpenCode, OpenClaw and Hermes now forward the edited provider ID; MCode forwards its own app/target/ID through the shared fields, and Grok Build uses its own namespace. A blank or redacted key resolves from the selected host's provider row; a nonblank draft key overrides it for that request only. Without a saved row, the draft can supply credentials directly. The helper runs the shared model-fetch service through the existing SSH session; fetching does not save a provider or invalidate queries. Explicit saves still use `ProviderService`, invalidate the selected target's provider queries and report success/failure through the normal form workflow.
- **Remote-adapted:** Numeric model limits and `maxTokensField` are not credentials; saved limits survive read → edit → save → reopen. A value already overwritten by an older helper cannot be reconstructed. Codex and Grok Build also store credentials in their top-level `settingsConfig.config` TOML. The helper masks these on list/editor reads so saved keys cannot reach the desktop or be mistaken for a draft. It restores placeholders from the remote row or shared live editor projection before a write; this includes inline tables, arrays and the normalized Codex route. A malformed TOML document is withheld rather than returned as raw text. Grok Build's structured fields cannot regenerate that withheld document; users must replace it in the raw editor or fix it on the host. An unresolved placeholder rejects the save without writing either the row or live files. Other apps' `config` strings are unchanged.
- **Unsupported/compatibility:** Helpers lacking `provider-model-fetch-draft` show a localized upgrade message without dispatching a model request when it needs a draft key, unsaved provider, or a blank/redacted credential header. Existing stored-key requests with no header restoration retain the `provider-model-fetch` wire shape. Command errors leave the helper session intact. Install the updated helper for the corrected list redaction; older helpers can still return unmasked TOML or mask model limits. Claude Desktop, Antigravity and Kimi account controls remain local. Live SSH, installed-version restart, and the specific reported app/provider were not exercised; regressions use fixture credentials, a temporary helper home and a loopback endpoint.

## Direct provider pointer and settings concurrency audit

- **Parity:** The provider list and switch actions share the target-scoped providers query. Local requests use the Tauri provider commands; remote requests go through `providersApi` → `remoteApi` with the selected profile and secret → Helper `providers state` / `current` / `switch`. Both use `ProviderService` and `mode::current`; existing validation, live writes on explicit switch, query invalidation and localized feedback are unchanged. Remote calls do not fall back to desktop provider or settings state.
- **Fixed:** Direct provider reads use a fresh settings snapshot on the executing host. An absent or deleted pointer, unreadable file after retries, or lossy settings parse falls back to SQLite's `is_current` without clearing the pointer or writing settings or live files. Active proxy route precedence and explicit routing-stop restoration are unchanged.
- **Parity:** Explicit settings mutations take an OS lock on a stable `settings.json.lock` in the resolved app data directory, read the latest valid document, and atomically apply changes. Read/parse or pre-commit write failure leaves disk and cache untouched. Updates preserve unknown keys in unchanged settings and retained objects; replacing or removing an entire value also replaces or removes its contents. Local Tauri and remote `settings save` share this path. A full payload is last-writer-wins for user-owned fields, not a patch or a conflict check; direct pointers and existing backend-owned settings merge from disk. Live Codex work runs outside the settings lock; rollback only reverts changes still matching that save.
- **Remaining risk:** Older processes do not honor the new lock or read contract; replace/reconnect existing Helper sessions after upgrading. Codex live side effects use existing mode locks and reload their settings inputs rather than applying a process-cached snapshot. Settings, SQLite and tool live files do not form one cross-process transaction; overlapping writes, old binaries, and file systems that do not enforce the file lock are outside this guarantee. The outbound-proxy startup diagnostic and route-stop semantics are outside this fix. The two-Helper regression uses a temporary home; it does not establish the cause of a reported real-host `baseURL` rollback.

## Feature Areas

| Feature area | Status | Notes |
| --- | --- | --- |
| Remote host profiles | remote-adapted | Stored locally because they describe SSH connection targets; remote passwords are local connection secrets, not provider secrets. |
| Helper install/update | remote-adapted | GUI and standalone installer share a locked, same-filesystem staging transaction. Only confirmed remote download failure permits desktop proxy-aware download/upload; uncertain transport/commit outcomes never auto-retry. Metadata validation precedes atomic replacement; this does not validate business/schema compatibility. |
| Helper version/update detection | remote-adapted | UI shows clean app version plus short build hash; comparison uses helper build internally. |
| Connection diagnosis | remote-adapted | Test/health first verify SSH and resolve Helper presence/executability, then read isolated metadata with one shared 60-second execution deadline. Both return structured health failures; the UI never implicitly repeats the test. SSH reachability, Helper metadata and the actual management session remain separate. Password auth retains Unix askpass and the Windows fork sidecar; missing portable sidecar blocks packaging. |
| Providers | parity | CRUD, switch, import, sort, live IDs, and universal providers route through remote commands. |
| Provider secrets | remote-adapted | Secrets stay on the remote host. Redacted values are preserved by shared restore logic. |
| Provider model discovery | remote-adapted | The selected helper uses the remote saved credential or a one-request draft. Draft/unsaved-provider requests and restoring credential headers require `provider-model-fetch-draft`; fetching never writes a provider. |
| MCP | parity | List, upsert, delete, app toggles, and import aggregation are target-aware. |
| Prompts | parity | CRUD, enable, import, and current prompt file content are target-aware. |
| Skills | parity | Install, uninstall, backups, restore, app toggles, unmanaged scan, app import, repos, update check, and update are target-aware. |
| Sessions | remote-adapted | List, delete, batch delete, and the copy/resume-command payloads are target-aware. **Session body reading is not supported on a remote target**: the v4 reader streams through a Tauri Channel from the local filesystem, and there is no helper equivalent yet, so the remote view keeps the list/delete actions only. Terminal resume stays local-only. |
| Hermes memory | parity | Memory, model config, limits, and enabled state are target-aware. |
| OpenClaw | parity | Default model, env, tools, and agents defaults are target-aware. |
| Apps page | parity | The v4 Apps page follows the management target: tool versions, install/update, conflict diagnosis, installation listing, the per-host visible-app switches and the app order all run against the selected host through the shared `tool_environment` logic. Local-only parts are hidden on a remote target (Claude Desktop installation checks, the Windows WSL shell override, and the client startup update check that feeds the local sidebar dot). |
| App mode / stack panel | parity | The v4 direct/route/stack panel is target-aware: a remote target reads and writes the selected host's mode state through the helper's `app-mode` commands, which are thin adapters over the same `mode::controller` logic the desktop uses (`get` / `enter` / `exit` / `set-route` / `direct-provider` / `takeover-status` / `exit-apps-in-mode` / `stack` / `set-stack-member` / `adopt-codex-catalog` / `restart-codex-daemon`). Stack member writes return a structured result so the partial-write warning survives the helper boundary. Local-only parts stay local: startup attach-failure notices and tray-driven "needs route" prompts are not sent for a remote target, and an old helper without the `app-mode` capability keeps the provider list but replaces the mode row with an explanation instead of failing controls. |
| Remote routing "apps in use" rows | parity | The routing settings block lists each app's effective mode and route for the selected host (same rows as local) and "exit all" exits that host's modes. |
| Pi / OMP (live status) | remote-adapted | With the `pi-native-state` capability (v4.1.0 helpers), the remote Pi and OMP current state and usage-script settings are read and written through the shared `PiStateService`, the same code the desktop uses. Older helpers keep the provider row and its stored `liveConfigManaged` flag only. |
| Oh My Pi (OMP) | parity | Providers (`~/.omp/agent/models.yml`, only the target entry is rewritten), MCP, prompts, skills, sessions and install/update run on the selected host through the shared Rust services, gated on the `omp` capability. Prompt saves restore the previous file and database row on failure. As on local, OMP has no local routing and no usage statistics. |
| OpenCode default model | parity | Reading and setting the default model use the helper's `opencode-default-model` capability; older helpers hide the control. |
| Usage first date | remote-adapted | The usage heatmap asks the host for its earliest record (`usage-first-date`). Older helpers fall back to the most recent span instead of loading forever. |
| Hermes Web UI | local-only | The embedded Hermes web panel and its ZIP/folder pickers are desktop features; remote Hermes work uses the target-aware memory/config surfaces. |
| Workspace view | local-only | The workspace/aggregate shell reads local runtimes and filesystem paths. |
| Project switcher (profiles) | local-only | Project profiles switch the local live config; the remote equivalent is the host profile list in Remote Servers. |
| Tray, terminal launch, deeplinks | local-only | These act on the desktop OS session; they never run against a remote target. |
| Open folder / copy path / ZIP picker / discovery cache | local-only | Filesystem and picker actions stay on the desktop. Skill discovery results are cached for the local target only so a remote scan can never fill the local cache. |
| Tool environment lifecycle | parity | Version check, install/update, conflict diagnosis, and installation listing are remote-adapted through the shared `tool_environment` logic; the Apps page (`appsPage`) now follows the management target, so the same rows work for a remote host via the helper (`tools versions` / `tools run` / `tools probe-installations` / `tools installations`). Local-only pieces stay hidden for a remote target: Claude Desktop installation checks, the Windows WSL shell override, and the client startup update check (that one keeps informing the local sidebar dot). Helper install/status checks additionally run a remote-only Claude Code native installer PATH postflight. The tool lifecycle has exactly one entry point per target: the Apps page. The remote settings environment tab keeps only the helper health/capability panel plus a link to the Apps page, and states the missing-`tools`-capability case instead of offering controls that would fail. |

## Known Unsupported / Next

| Item | Status | Why |
| --- | --- | --- |
| Remote session body reading | unsupported | v4 reads transcripts through a Tauri Channel over local files; no helper protocol equivalent yet. List, delete and copy/resume payloads remain available. |
| Remote tool uninstall | unsupported | v4.0.21 added an uninstall plan/preview step that has no helper command yet; the Apps page offers install/update only on a remote target. |
| Native login and launch for configuration-only apps | local-only | The helper exposes custom provider settings only. Older helpers hide the app on the remote target. |
| Claude / Kimi / Agy native account login | local-only | Browser and desktop login flows run on this machine; the Auth Center shows these sections for the local target only. |
| Local routing client host | local-only | The proxy client-host setting describes this machine's listener; it is hidden on a remote target. |
| Remote terminal resume | local-only | Opens a local terminal. |
| Remote local proxy takeover / hot switch | local-only | The takeover runtime is the desktop app's; remote routing uses the host's own runtime through helper commands. |

## Connection / Helper Safety Audit (unreleased)

### Call chain and local/remote boundary

- Remote Servers → `RemoteHealthPanel` and Settings → `RemoteHealthSection` use `remoteApi.testConnection/checkHealth/installHelper(profile, secret)` → Tauri remote commands → SSH adapters. No local provider/config API is a source of remote state. Local Settings/Environment continues to use its existing shared services; SSH profiles and helper bootstrap are **remote-adapted**, not replacements for local environment controls.
- Tests start with the transport-only `scripts/probe-remote-helper.sh`: `presence` distinguishes missing / non-executable / executable (including bare PATH names, `~/`, spaces and non-ASCII). Only then does isolated `status` run. Helper exit 255 is normalized by the remote shell to a helper execution failure, not SSH authentication. Health carries `failureStage` + stable `failureCode`; optional latest-release lookup is a separate bounded desktop HTTP request.
- `remote/execution.rs` uses one tokio SSH child, a deadline covering stdin/stdout/stderr/wait, concurrent binary upload/output draining, and kill + wait on timeout. Windows `CREATE_NO_WINDOW` and host-key verification remain enabled. Reaping the local SSH child **does not prove remote cancellation**.
- `useTargetAsyncGeneration` resets HealthPanel state and rejects late completion/toast/finally updates on profile host/port/user/path/auth/password changes, target switches and unmount. Install failure preserves the last confirmed health. Existing session command-level failures and unit success are unchanged. Confirmed install closes only a session matching the installed connection identity, not a newer host reusing its profile ID.
- A successful test means SSH + **metadata available**, not a connected management session or a usable production database/runtime. Only actual manager states show management-session ready. No eager session creation, automatic install, or dangerous host-switch action was added.
- Consumers of the new structured `checkHealth` failure contract were traced: settings and HealthPanel display layered state; `useTargetCapabilityState` treats unreachable/helper failure as **error**, not unsupported; managed auth reports a retryable health error without querying local/remote accounts on failed health. Connectivity-check controls remain disabled without a confirmed capability (as before); this batch does not add a separate diagnostics panel there.

### Install state machine / preservation contract

1. Resolve actual remote Linux/macOS architecture and destination, reject symlink/special targets, acquire `<helper>.install-lock` without stealing it; record phase. Both entry points use `scripts/install-remote-helper.sh`, embedded by desktop `include_str!`.
2. Download or receive to a private staging directory **beside the destination**. Preserve an existing regular file's mode; do not replace it yet. Remote curl/wget inherits the SSH environment proxy; it no longer executes old `routing-config global-outbound` (which initializes the DB). Desktop fallback uses shared `proxy::http_client::get()` and never changes proxy settings.
3. Run candidate metadata in `env -i` with temporary HOME/XDG_CONFIG_HOME/CC_SWITCH_TEST_HOME. The known no-desktop helper store resolves `app_paths.json` under that temporary home; inherited overrides are removed. This is configuration isolation for known fork helpers, **not an arbitrary-executable sandbox or artifact signature validation**. Current config/helper code has no portable.ini path override. New exact normalized `status` returns shared compile metadata before config-copy, migration retry, DB/proxy initialization; other commands and serve retain normal startup initialization.
4. Validate a strict single-record metadata JSON subset (unique envelope/data fields, required fields and capabilities); Rust decodes the same shared `StatusPayload`. Validation/transfer/permission failures leave the old path, bytes, mode and running session intact. Same-filesystem rename is the sole commit point. No speculative rollback after commit.
5. Only reserved `download-failed` exit 69 with the matching final marker and reaped SSH authorizes local-network fallback. Auth/host-key/platform/permission/validation/lock errors do not. A transport deadline is **uncertain**, not an automatic fallback trigger: this deliberately favors non-overlapping installs over the earlier timeout-fallback behavior. Lost/invalid ack, unknown exit or cleanup failure after possible commit is also explicitly uncertain in UI; retain old session and inspect remote lock/phase/version before retrying. Locks left by untrappable death require manual verification, never automatic deletion.

### Focused verification and remaining risks

- Temporary-only fixtures cover process deadline/reap, binary stdin + large stdout/stderr, PATH/non-executable/missing probes, isolated old-helper writes, duplicate/malformed metadata, staging/rename failures, lock refusal, exact fallback classification, post-commit ack failure, target/credential late results, query routing, session command-failure preservation and identity-safe close. A SQLite fixture with `user_version=9999` verifies metadata never opens/migrates the newer DB or follows its store override.
- Desktop cargo dep-info explicitly lists both embedded shell scripts; `include_str!` tracks rebuilds without a build.rs watcher. They are desktop transport code, not compiled by the no-default-feature helper, so helper-artifact workflow paths are intentionally unchanged. Windows packaging boundary checks enforce the fork askpass sidecar and the shared no-console constructor.
- Metadata installation validation is deliberately **fail-closed**: the shell accepts only the documented compact metadata schema and Rust uses `deny_unknown_fields`. Future helper releases adding status fields/formatting require an explicit compatibility design and synchronized validation changes; arbitrary newer helpers are not automatically accepted.
- **Not verified on real hosts:** Windows OpenSSH password login/MSI/portable execution; Linux/macOS SSH hangup and process-group behavior; real proxy/GitHub download fallback; deployed binary upgrade/runtime/DB compatibility. No real SSH, app launch, user home migration, CI/full suite or release was performed. Automatic remote process termination, stale-lock recovery, binary signature verification, and a production-schema compatibility preflight remain unsupported in this batch.

## Current Next Items

1. Keep local-only proxy takeover and hot-switch hooks out of remote UI paths. Remote app routing must continue to use routing app config and helper runtime commands instead.
2. Keep checking new upstream local settings additions against this matrix during upstream merges.

## Audit Note

Audited while landing the upstream v4.0.4 baseline (fork 4.0.5). The mechanical pass behind this table:

- the capability strings used by UI gates were compared with the helper's `remote_capabilities` list. That check did not cover the desktop's `RemoteCapability` conversion; see the correction below. Helper advertisement alone does not prove that a capability reaches the UI;
- the only frontend files that mix `target.type === "remote"` with local `invoke(` calls are the `src/lib/api/*` adapter modules, each branching remote → helper and local → Tauri command (covered by the target-routing tests);
- local-only surfaces are guarded at the entry point: the tray/terminal/deeplink actions, the workspace view, the project switcher, the Hermes web panel, the Apps desktop row, and the WSL shell override. The app mode/stack panel is shared with the remote target, and only its desktop-specific extras (startup attach failures, tray-routed prompts) stay local.

### Capability transport correction (after v4.0.7)

A read-only status query on the user's host returned Helper 4.0.6 (`766f27f4`), including `app-mode` and `provider-editor`. Both capabilities were missing from the desktop `RemoteCapability` enum and `parse_remote_capability` mapping, so the health response dropped them before the shared UI could use them. This was a desktop adapter defect, not an unsupported helper.

The correction preserves the existing parity workflows and local behavior: forward both capabilities, read installed capabilities over SSH without a GitHub release lookup, and distinguish pending/failed capability checks from confirmed lack of support. The settings page refresh/install actions also invalidate the selected target's capability cache. Full health checks still query release metadata, with a 15-second request limit and a separate update-check error. No provider, routing or tool configuration is changed by these checks.

The earlier helper-command runs did not validate this desktop conversion. The correction is included in the v4.0.8 desktop release. The user's Helper 4.0.6 already reports both capabilities and does not need replacement; update the desktop app. Per the user's instruction, no tests or test plan were added or run for this follow-up; validation is limited to code review, type/compile and format checks.

### Real-host run (B10, first pass)

Executed against a throwaway Ubuntu 22.04 x86_64 host over SSH (no pre-existing CC Switch data; nothing left behind afterwards):

- The app's own helper install command ran end to end: release download on the host, capability check, `status` verification. It installed the **published 3.20.2 helper** (the fork's `remote-helper-latest` line is still the 3.20.x build), so this pass covered the upgrade path "v4 app + older helper".
- 24 of 34 read commands and 6 of 16 write commands succeeded on that host (providers, settings, routing config/runtime, MCP, prompts, skills, sessions, usage, auth, import-export, tools versions, openclaw, universal providers).
- The old helper is **downward compatible with everything the v4 app calls except exactly the v4 additions**. Comparing the published build's source (`836797ab`) with this branch: 33 → 34 capabilities (+`provider-editor`, +`app-mode`, +`connectivity-check`; −`common-config`, −`stream-check`, both retired upstream) and 174 → 189 dispatched subcommands (+16 / −1): `app-mode` ×11, `providers add-editor` / `editor-view` / `update-editor`, `tools installations`, `connectivity-check provider`. Those are the only commands an old helper rejects.
- Correction to the first pass: `tools probe-installations` **is** supported by the old helper — the earlier "unsupported" line was a missing payload in the probe script, not a helper gap (re-verified on the host with the right arity). Since `tools installations` is only a v4 rename of the same shared function (`list_tool_installations` = `probe_tool_installations`), `remote_list_tool_installations` now **falls back to `tools probe-installations`** when a helper rejects the new spelling, so old-helper users still get install paths/source/conflicts.
- The three genuinely v4-only families are gated in the UI and degrade rather than error: `provider-editor` falls back to the library row, `connectivity-check` disables the check button, `app-mode` keeps the provider list and only replaces the mode row.
- Isolation held on real hardware: `/root/.cc-switch` was never created (`find` returned zero files), all state stayed in `~/.cc-switch-remote` (`cc-switch.db`, `settings.json` with 0600, `model-pricing.json`), and a remote provider switch wrote the host's `~/.codex/config.toml` as designed.
- Failure preservation held: a broken `settings save` payload returned an error and left `settings.json` byte-identical (md5 unchanged).
- Finding fixed because of this run: an older helper **advertises a capability group but not every v4 subcommand inside it** (`tools installations`), which capability gating cannot catch. The remote layer now maps `unsupported_command` / "Unsupported retired command" to a "remote helper is too old, update it" message (with a note to report the raw text if the helper is already current, because a wrong argument shape produces the same helper error) in both the one-shot SSH path and the long-lived session path.

The v4 helper was then verified **on the same real host**, installed through the app's own install command from this fork's `remote-helper-latest` release: the helper reports `version 4.0.5` / build `46b2e174`, advertises the 34 capabilities above (including `app-mode`, `provider-editor`, `connectivity-check`), and drives the v4-only features for real — `app-mode get/takeover-status/stack` read back mode and stack state, `enter` (direct and route), `set-route`, `set-stack-member` (structured `{notice,error,partial}`), `exit`, `direct-provider`, `exit-apps-in-mode` and `routing-runtime stop` all succeed, and `tools installations` works alongside `tools probe-installations`. In that pass 20/21 read commands and 11/11 write commands succeeded (the one error was the probe asking for connectivity of a provider it had not created yet), broken settings payloads were still rejected with `settings.json` byte-identical, `/root/.cc-switch` stayed empty, and the routing ports were free afterwards.

### Helper release chain

The helper artifacts the app downloads now come from **this fork's** release chain (`PowerDi/cc-switch-remote`, tag `remote-helper-latest`), which is also where `helper-artifacts.yml` publishes (`$GITHUB_REPOSITORY`). The inherited `xiaoY233/cc-switch-remote` chain is no longer maintained by this project and its last helper build is still `836797ab` (the 3.20.x line), so an app that still points there installs a pre-v4 helper. Three places had to agree for a v4 helper to reach users, and all three were moved to the fork: `HELPER_RELEASE_REPO` (`remote/ssh.rs`), the helper-tag lookup URL (`commands/remote.rs`), and the standalone installer default (`scripts/install-remote-helper.sh`); both environment overrides (`CC_SWITCH_REMOTE_HELPER_RELEASE_REPO`, `CC_SWITCH_REPO`) keep working, and `scripts/fork-config-boundary.test.mjs` now fails if `xiaoY233` reappears in those sources.

Consequence for already-installed builds: any app released while the download source still said `xiaoY233` keeps looking there, so those installations need one manual update (download the fork release and install it) before in-app helper installs pick up the v4 helper.

Still unverified: non-x86_64 / macOS hosts, and the release chain (tag, `latest.json`, signatures, asset names).
