use crate::error::AppError;
use crate::remote::ssh::{
    build_ssh_serve_args, configure_password_auth_for_tokio, normalize_remote_stderr,
};
use crate::remote::types::{
    RemoteCommandError, RemoteConnectionSecret, RemoteHostProfile, RemoteSessionState,
    RemoteSessionStatus,
};
use once_cell::sync::Lazy;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, Mutex as SyncMutex, Once};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::Mutex;
use tokio::time::Instant;

// Tool installs and upgrades can legitimately take several minutes on remote
// servers. Timing out the helper session also tears down any in-process remote
// routing runtime, so keep this higher than normal UI request timeouts.
const REMOTE_SESSION_REQUEST_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const REMOTE_SESSION_IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const REMOTE_SESSION_SWEEP_INTERVAL: Duration = Duration::from_secs(5);

static REMOTE_SESSION_MANAGER: Lazy<RemoteSessionManager> =
    Lazy::new(RemoteSessionManager::default);

pub fn remote_session_manager() -> &'static RemoteSessionManager {
    &REMOTE_SESSION_MANAGER
}

#[cfg(unix)]
type PasswordAuthGuard = tempfile::TempPath;

#[cfg(windows)]
type PasswordAuthGuard = std::path::PathBuf;

#[cfg(not(any(unix, windows)))]
type PasswordAuthGuard = ();

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoteSessionRequestLine<'a> {
    id: &'a str,
    command: &'a [String],
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSessionResponseLine {
    pub id: String,
    pub ok: bool,
    pub data: Option<Value>,
    pub error: Option<RemoteCommandError>,
    /// Absent on older helpers. `true` means this very process owns a route.
    pub session_routing_running: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteSessionError {
    InvalidJson(String),
    MissingData,
    CommandFailed(RemoteCommandError),
    Transport(String),
    Io(String),
    Timeout,
    Closed,
}

impl std::fmt::Display for RemoteSessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidJson(message) => {
                write!(f, "Remote session returned invalid JSON: {message}")
            }
            Self::MissingData => write!(f, "Remote session returned ok without data"),
            Self::CommandFailed(error) => {
                // 与 ssh 路径同一套说法：老 helper 广告了能力组、但没有 v4 新增的子命令时，
                // 别把「Supported commands: …」原样丢给用户。
                if crate::remote::ssh::is_stale_helper_command_error(&error.code, &error.message) {
                    write!(
                        f,
                        "远程 Helper 版本过旧，不支持该操作。请在远端更新 Helper 后重试；若 Helper 已是最新，请连同下面原文一并反馈 (helper does not support this command; update the remote helper, or report the raw message below if it is already current): {}",
                        error.message
                    )
                } else {
                    write!(f, "{}: {}", error.code, error.message)
                }
            }
            Self::Transport(message) => write!(f, "{message}"),
            Self::Io(message) => write!(f, "Remote session I/O failed: {message}"),
            Self::Timeout => write!(f, "Remote session command timed out"),
            Self::Closed => write!(
                f,
                "Remote helper session closed before returning a response"
            ),
        }
    }
}

impl std::error::Error for RemoteSessionError {}

pub fn parse_session_response_line(
    line: &str,
) -> Result<RemoteSessionResponseLine, RemoteSessionError> {
    serde_json::from_str(line).map_err(|error| RemoteSessionError::InvalidJson(error.to_string()))
}

pub fn build_session_request_line(
    id: &str,
    command: &[String],
) -> Result<String, RemoteSessionError> {
    serde_json::to_string(&RemoteSessionRequestLine { id, command })
        .map_err(|error| RemoteSessionError::InvalidJson(error.to_string()))
}

pub struct RemoteSessionManager {
    sessions: Arc<Mutex<HashMap<String, ManagedRemoteSession>>>,
    starter: Arc<dyn RemoteSessionStarter>,
    idle_reaper: Once,
}

struct ManagedRemoteSession {
    identity: Option<RemoteSessionIdentity>,
    generation: u64,
    status: RemoteSessionStatus,
    executor: Option<Arc<dyn RemoteSessionExecutor>>,
    pending: Option<Arc<tokio::sync::Notify>>,
    activity: Arc<SessionActivity>,
}

struct SessionActivity {
    commands: Mutex<()>,
    state: SyncMutex<SessionActivityState>,
}

struct SessionActivityState {
    in_flight: usize,
    idle_since: Instant,
    owns_routing: bool,
    device_logins: HashMap<(String, [u8; 32]), Instant>,
}

impl Default for SessionActivity {
    fn default() -> Self {
        Self {
            commands: Mutex::new(()),
            state: SyncMutex::new(SessionActivityState {
                in_flight: 0,
                idle_since: Instant::now(),
                owns_routing: false,
                device_logins: HashMap::new(),
            }),
        }
    }
}

impl SessionActivity {
    fn lock(&self) -> std::sync::MutexGuard<'_, SessionActivityState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }
}

impl SessionActivityState {
    fn can_reap(&mut self, now: Instant) -> bool {
        self.device_logins.retain(|_, expires| *expires > now);
        self.in_flight == 0
            && !self.owns_routing
            && self.device_logins.is_empty()
            && now.saturating_duration_since(self.idle_since) >= REMOTE_SESSION_IDLE_TIMEOUT
    }

    fn record_reply(&mut self, command: &[String], reply: &RemoteSessionResponseLine) {
        let mut args = command.iter().map(String::as_str);
        let group = args.next();
        let action = args.next();
        if let Some(running) = reply.session_routing_running {
            self.owns_routing = running;
        } else {
            // Old helpers cannot distinguish their own server from a daemon.
            // A failed start can have started a server before reporting an error.
            let unsupported = reply
                .error
                .as_ref()
                .is_some_and(|e| e.code == "unsupported_command");
            match (group, action) {
                (Some("routing-runtime"), Some("start")) | (Some("app-mode"), Some("enter"))
                    if !unsupported =>
                {
                    self.owns_routing = true
                }
                (Some("routing-config"), Some("set-app")) if !unsupported => {
                    // Disabling one app does not prove the others have stopped.
                    let enabled = args
                        .next()
                        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                        .and_then(|config| config["enabled"].as_bool());
                    self.owns_routing |= enabled != Some(false);
                }
                (Some("routing-runtime"), Some("stop" | "daemon-stop")) if reply.ok => {
                    self.owns_routing = false;
                }
                (Some("routing-runtime"), Some("status" | "daemon-status"))
                    if reply.ok
                        && reply
                            .data
                            .as_ref()
                            .and_then(|data| data.get("running"))
                            .and_then(Value::as_bool)
                            == Some(false) =>
                {
                    self.owns_routing = false
                }
                _ => {}
            }
        }
        if group != Some("auth") || !reply.ok {
            return;
        }
        let Some(provider) = args.next() else { return };
        match action {
            Some("start-login") => {
                if let Some(data) = reply.data.as_ref() {
                    if let Some(code) = data.get("device_code").and_then(Value::as_str) {
                        let seconds = data
                            .get("expires_in")
                            .and_then(Value::as_u64)
                            .unwrap_or(900);
                        let expires =
                            Instant::now() + Duration::from_secs(seconds.clamp(1, 86_400));
                        self.device_logins.insert(
                            (provider.to_string(), Sha256::digest(code.as_bytes()).into()),
                            expires,
                        );
                    }
                }
            }
            Some("poll") if reply.data.as_ref().is_some_and(|data| !data.is_null()) => {
                if let Some(code) = args.next() {
                    self.device_logins
                        .remove(&(provider.to_string(), Sha256::digest(code.as_bytes()).into()));
                }
            }
            Some("cancel") if reply.data.as_ref().and_then(Value::as_bool) == Some(true) => {
                if let Some(code) = args.next() {
                    self.device_logins
                        .remove(&(provider.to_string(), Sha256::digest(code.as_bytes()).into()));
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RemoteSessionIdentity {
    profile_id: String,
    host: String,
    port: u16,
    username: String,
    auth_method: crate::remote::types::RemoteAuthMethod,
    helper_path: String,
    password_fingerprint: Option<[u8; 32]>,
}

impl RemoteSessionIdentity {
    fn new(profile: &RemoteHostProfile, secret: Option<&RemoteConnectionSecret>) -> Self {
        Self {
            profile_id: profile.id.clone(),
            host: profile.host.clone(),
            port: profile.port,
            username: profile.username.clone(),
            auth_method: profile.auth_method.clone(),
            helper_path: profile.helper_path.clone(),
            password_fingerprint: secret
                .and_then(|value| value.password.as_deref())
                .map(|password| Sha256::digest(password.as_bytes()).into()),
        }
    }
}

trait RemoteSessionExecutor: Send + Sync {
    fn execute<'a>(
        &'a self,
        request_id: &'a str,
        command: &'a [String],
    ) -> Pin<
        Box<dyn Future<Output = Result<RemoteSessionResponseLine, RemoteSessionError>> + Send + 'a>,
    >;

    fn close<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}

type RemoteSessionStartFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Arc<dyn RemoteSessionExecutor>, AppError>> + Send + 'a>>;

trait RemoteSessionStarter: Send + Sync {
    fn start<'a>(
        &'a self,
        profile: &'a RemoteHostProfile,
        secret: Option<&'a RemoteConnectionSecret>,
    ) -> RemoteSessionStartFuture<'a>;
}

struct ProcessSessionStarter;

impl RemoteSessionStarter for ProcessSessionStarter {
    fn start<'a>(
        &'a self,
        profile: &'a RemoteHostProfile,
        secret: Option<&'a RemoteConnectionSecret>,
    ) -> RemoteSessionStartFuture<'a> {
        Box::pin(async move {
            let process = RemoteSessionProcess::start(profile, secret).await?;
            let executor: Arc<dyn RemoteSessionExecutor> = Arc::new(Mutex::new(process));
            Ok(executor)
        })
    }
}

impl Default for RemoteSessionManager {
    fn default() -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            starter: Arc::new(ProcessSessionStarter),
            idle_reaper: Once::new(),
        }
    }
}

pub(crate) struct RemoteSessionLease {
    executor: Arc<dyn RemoteSessionExecutor>,
    generation: u64,
    activity: Arc<SessionActivity>,
}

impl RemoteSessionLease {
    fn acquire(session: &ManagedRemoteSession, executor: Arc<dyn RemoteSessionExecutor>) -> Self {
        session.activity.lock().in_flight += 1;
        Self {
            executor,
            generation: session.generation,
            activity: session.activity.clone(),
        }
    }
}

impl Drop for RemoteSessionLease {
    fn drop(&mut self) {
        let mut state = self.activity.lock();
        state.in_flight -= 1;
        if state.in_flight == 0 {
            state.idle_since = Instant::now();
        }
    }
}

impl ManagedRemoteSession {
    fn reset_to_idle(&mut self) {
        self.generation = self.generation.saturating_add(1);
        self.identity = None;
        if let Some(notify) = self.pending.take() {
            notify.notify_waiters();
        }
        self.status.state = RemoteSessionState::Idle;
        self.status.last_error = None;
        self.status.active_request_id = None;
        self.activity = Arc::default();
    }
}

impl RemoteSessionManager {
    #[cfg(test)]
    fn with_starter(starter: Arc<dyn RemoteSessionStarter>) -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            starter,
            idle_reaper: Once::new(),
        }
    }

    fn ensure_idle_reaper(&self) {
        self.idle_reaper.call_once(|| {
            let sessions = Arc::downgrade(&self.sessions);
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(REMOTE_SESSION_SWEEP_INTERVAL);
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    tick.tick().await;
                    let Some(sessions) = sessions.upgrade() else {
                        break;
                    };
                    for executor in Self::take_idle_executors(&sessions).await {
                        executor.close().await;
                    }
                }
            });
        });
    }

    async fn take_idle_executors(
        sessions: &Mutex<HashMap<String, ManagedRemoteSession>>,
    ) -> Vec<Arc<dyn RemoteSessionExecutor>> {
        let mut sessions = sessions.lock().await;
        let now = Instant::now();
        let mut idle = Vec::new();
        for session in sessions.values_mut() {
            if session.executor.is_some()
                && session.pending.is_none()
                && session.activity.lock().can_reap(now)
            {
                idle.extend(session.executor.take());
                session.reset_to_idle();
            }
        }
        idle
    }

    pub async fn status(&self, profile_id: &str) -> RemoteSessionStatus {
        self.sessions
            .lock()
            .await
            .get(profile_id)
            .map(|session| session.status.clone())
            .unwrap_or(RemoteSessionStatus {
                profile_id: profile_id.to_string(),
                state: RemoteSessionState::Idle,
                last_error: None,
                active_request_id: None,
            })
    }

    #[allow(dead_code)]
    pub(crate) async fn set_status(&self, status: RemoteSessionStatus) {
        let mut sessions = self.sessions.lock().await;
        sessions
            .entry(status.profile_id.clone())
            .and_modify(|session| session.status = status.clone())
            .or_insert(ManagedRemoteSession {
                identity: None,
                generation: 0,
                status,
                executor: None,
                pending: None,
                activity: Arc::default(),
            });
    }

    async fn set_status_if_generation(
        &self,
        profile_id: &str,
        generation: u64,
        status: RemoteSessionStatus,
    ) {
        let mut sessions = self.sessions.lock().await;
        if let Some(session) = sessions.get_mut(profile_id) {
            if session.generation == generation {
                session.status = status;
            }
        }
    }

    /// Helper installation uses a separate transport. Keep an existing matching
    /// session alive during staging, without starting a connection for install.
    pub(crate) async fn hold_for_install(
        &self,
        profile: &RemoteHostProfile,
        secret: Option<&RemoteConnectionSecret>,
    ) -> Option<RemoteSessionLease> {
        let identity = RemoteSessionIdentity::new(profile, secret);
        let sessions = self.sessions.lock().await;
        let session = sessions
            .get(&profile.id)
            .filter(|s| s.identity.as_ref() == Some(&identity))?;
        Some(RemoteSessionLease::acquire(
            session,
            session.executor.clone()?,
        ))
    }

    pub async fn close(&self, profile_id: &str) -> bool {
        self.close_matching(profile_id, None).await
    }

    /// A completed install for an old host/credential must not close a newer
    /// management session that happens to reuse the same saved profile ID.
    pub async fn close_for_identity(
        &self,
        profile: &RemoteHostProfile,
        secret: Option<&RemoteConnectionSecret>,
    ) -> bool {
        self.close_matching(
            &profile.id,
            Some(RemoteSessionIdentity::new(profile, secret)),
        )
        .await
    }

    async fn close_matching(
        &self,
        profile_id: &str,
        expected: Option<RemoteSessionIdentity>,
    ) -> bool {
        let session = {
            let mut sessions = self.sessions.lock().await;
            let Some(session) = sessions.get_mut(profile_id) else {
                return false;
            };
            if expected
                .as_ref()
                .is_some_and(|identity| session.identity.as_ref() != Some(identity))
            {
                return false;
            }
            let existed = session.identity.is_some() || session.executor.is_some();
            let executor = session.executor.take();
            session.reset_to_idle();
            (existed, executor)
        };
        if session.0 {
            if let Some(executor) = session.1 {
                executor.close().await;
            }
            true
        } else {
            false
        }
    }

    pub async fn execute_json<T>(
        &self,
        profile: RemoteHostProfile,
        secret: Option<RemoteConnectionSecret>,
        helper_args: Vec<String>,
    ) -> Result<T, AppError>
    where
        T: DeserializeOwned + Send + 'static,
    {
        let value = self.execute_value(profile, secret, helper_args).await?;
        serde_json::from_value(value).map_err(|error| {
            AppError::Message(format!("Remote session returned invalid data: {error}"))
        })
    }

    async fn execute_value(
        &self,
        profile: RemoteHostProfile,
        secret: Option<RemoteConnectionSecret>,
        helper_args: Vec<String>,
    ) -> Result<Value, AppError> {
        self.ensure_idle_reaper();
        let request_id = uuid::Uuid::new_v4().to_string();
        let lease = self
            .get_or_start_executor(&profile, secret.as_ref())
            .await?;
        // Keep IPC and state updates in the same order, including failed commands.
        // The lease is counted before this wait, so queued work cannot be reaped.
        let _command = lease.activity.commands.lock().await;
        {
            let mut sessions = self.sessions.lock().await;
            let Some(session) = sessions.get_mut(&profile.id).filter(|session| {
                session.generation == lease.generation
                    && Arc::ptr_eq(&session.activity, &lease.activity)
                    && session.executor.is_some()
            }) else {
                return Err(AppError::Message(RemoteSessionError::Closed.to_string()));
            };
            session.status = RemoteSessionStatus {
                profile_id: profile.id.clone(),
                state: RemoteSessionState::Busy,
                last_error: None,
                active_request_id: Some(request_id.clone()),
            };
        }

        let session_result = tokio::time::timeout(
            REMOTE_SESSION_REQUEST_TIMEOUT,
            lease.executor.execute(&request_id, &helper_args),
        )
        .await
        .unwrap_or(Err(RemoteSessionError::Timeout))
        .and_then(|reply| {
            lease.activity.lock().record_reply(&helper_args, &reply);
            if reply.ok {
                Ok(reply.data.unwrap_or(Value::Null))
            } else {
                Err(RemoteSessionError::CommandFailed(reply.error.unwrap_or(
                    RemoteCommandError {
                        code: "remote_error".to_string(),
                        message: "Remote helper command failed".to_string(),
                    },
                )))
            }
        });

        match &session_result {
            Ok(_) => {
                self.set_status_if_generation(
                    &profile.id,
                    lease.generation,
                    RemoteSessionStatus {
                        profile_id: profile.id.clone(),
                        state: RemoteSessionState::Ready,
                        last_error: None,
                        active_request_id: None,
                    },
                )
                .await;
            }
            Err(error) => {
                let failed_status = RemoteSessionStatus {
                    profile_id: profile.id.clone(),
                    state: RemoteSessionState::Failed,
                    last_error: Some(error.to_string()),
                    active_request_id: None,
                };

                if should_drop_executor_after_error(error) {
                    // 传输层已经不可用：丢掉 executor 并清掉 pending，但不移除 identity。
                    // 下一次调用会走「同一 identity、没有 executor / pending」的重启分支重建会话；
                    // 以前这里只把 executor 置空，紧接着的下一次调用会撞上 unreachable!() 并 panic
                    // （v4.0.5 在真实用户主机上就是这样：命令永不返回，界面一直转圈）。
                    let dropped = {
                        let mut sessions = self.sessions.lock().await;
                        match sessions.get_mut(&profile.id) {
                            Some(session) if session.generation == lease.generation => {
                                session.status = failed_status;
                                session.pending = None;
                                session.activity = Arc::default();
                                session.executor.take()
                            }
                            _ => None,
                        }
                    };
                    if let Some(executor) = dropped {
                        executor.close().await;
                    }
                } else {
                    self.set_status_if_generation(&profile.id, lease.generation, failed_status)
                        .await;
                }
            }
        }

        session_result.map_err(|error| AppError::Message(error.to_string()))
    }

    async fn get_or_start_executor(
        &self,
        profile: &RemoteHostProfile,
        secret: Option<&RemoteConnectionSecret>,
    ) -> Result<RemoteSessionLease, AppError> {
        let identity = RemoteSessionIdentity::new(profile, secret);
        loop {
            enum StartAction {
                Reuse(RemoteSessionLease),
                Wait {
                    generation: u64,
                    waiter: Pin<Box<dyn Future<Output = ()> + Send>>,
                },
                Start {
                    generation: u64,
                    stale_executor: Option<Arc<dyn RemoteSessionExecutor>>,
                    stale_pending: Option<Arc<tokio::sync::Notify>>,
                    pending: Arc<tokio::sync::Notify>,
                },
            }

            let action = {
                let mut sessions = self.sessions.lock().await;
                if let Some(session) = sessions.get_mut(&identity.profile_id) {
                    if session.identity.as_ref() == Some(&identity) {
                        if let Some(executor) = &session.executor {
                            StartAction::Reuse(RemoteSessionLease::acquire(
                                session,
                                executor.clone(),
                            ))
                        } else if let Some(pending) = &session.pending {
                            StartAction::Wait {
                                generation: session.generation,
                                waiter: Box::pin(pending.clone().notified_owned()),
                            }
                        } else {
                            // 上一次会话因传输层错误被丢弃（executor 与 pending 都空）但 identity 未变：
                            // 重新启动一个会话，绝不 panic。
                            let last_error = session.status.last_error.clone();
                            let pending = Arc::new(tokio::sync::Notify::new());
                            session.pending = Some(pending.clone());
                            session.status = RemoteSessionStatus {
                                profile_id: identity.profile_id.clone(),
                                state: RemoteSessionState::Connecting,
                                last_error,
                                active_request_id: None,
                            };
                            StartAction::Start {
                                generation: session.generation,
                                stale_executor: None,
                                stale_pending: None,
                                pending,
                            }
                        }
                    } else {
                        let previous = sessions.remove(&identity.profile_id);
                        let generation = previous
                            .as_ref()
                            .map(|session| session.generation.saturating_add(1))
                            .unwrap_or(1);
                        let pending = Arc::new(tokio::sync::Notify::new());
                        let stale_executor = previous
                            .as_ref()
                            .and_then(|session| session.executor.clone());
                        let stale_pending = previous.and_then(|session| session.pending);
                        sessions.insert(
                            identity.profile_id.clone(),
                            ManagedRemoteSession {
                                identity: Some(identity.clone()),
                                generation,
                                status: RemoteSessionStatus {
                                    profile_id: identity.profile_id.clone(),
                                    state: RemoteSessionState::Connecting,
                                    last_error: None,
                                    active_request_id: None,
                                },
                                executor: None,
                                pending: Some(pending.clone()),
                                activity: Arc::default(),
                            },
                        );
                        StartAction::Start {
                            generation,
                            stale_executor,
                            stale_pending,
                            pending,
                        }
                    }
                } else {
                    let pending = Arc::new(tokio::sync::Notify::new());
                    sessions.insert(
                        identity.profile_id.clone(),
                        ManagedRemoteSession {
                            identity: Some(identity.clone()),
                            generation: 1,
                            status: RemoteSessionStatus {
                                profile_id: identity.profile_id.clone(),
                                state: RemoteSessionState::Connecting,
                                last_error: None,
                                active_request_id: None,
                            },
                            executor: None,
                            pending: Some(pending.clone()),
                            activity: Arc::default(),
                        },
                    );
                    StartAction::Start {
                        generation: 1,
                        stale_executor: None,
                        stale_pending: None,
                        pending,
                    }
                }
            };

            match action {
                StartAction::Reuse(lease) => return Ok(lease),
                StartAction::Wait { generation, waiter } => {
                    waiter.await;
                    let remains_current = self
                        .sessions
                        .lock()
                        .await
                        .get(&identity.profile_id)
                        .is_some_and(|session| {
                            session.generation == generation
                                && session.identity.as_ref() == Some(&identity)
                        });
                    if !remains_current {
                        return Err(AppError::Message(
                            "Remote session start superseded by newer connection identity"
                                .to_string(),
                        ));
                    }
                }
                StartAction::Start {
                    generation,
                    stale_executor,
                    stale_pending,
                    pending,
                } => {
                    if let Some(notify) = stale_pending {
                        notify.notify_waiters();
                    }
                    if let Some(executor) = stale_executor {
                        executor.close().await;
                    }
                    let started = self.starter.start(profile, secret).await;
                    match started {
                        Ok(executor) => {
                            let published = {
                                let mut sessions = self.sessions.lock().await;
                                match sessions.get_mut(&identity.profile_id) {
                                    Some(session)
                                        if session.generation == generation
                                            && session.identity.as_ref() == Some(&identity) =>
                                    {
                                        session.executor = Some(executor.clone());
                                        session.pending = None;
                                        session.status = RemoteSessionStatus {
                                            profile_id: identity.profile_id.clone(),
                                            state: RemoteSessionState::Ready,
                                            last_error: None,
                                            active_request_id: None,
                                        };
                                        Some(RemoteSessionLease::acquire(session, executor.clone()))
                                    }
                                    _ => None,
                                }
                            };
                            pending.notify_waiters();
                            if let Some(lease) = published {
                                return Ok(lease);
                            }
                            executor.close().await;
                            return Err(AppError::Message(
                                "Remote session start superseded by newer connection identity"
                                    .to_string(),
                            ));
                        }
                        Err(error) => {
                            let mut sessions = self.sessions.lock().await;
                            if let Some(session) = sessions.get_mut(&identity.profile_id) {
                                if session.generation == generation {
                                    session.pending = None;
                                    session.identity = None;
                                    session.status = RemoteSessionStatus {
                                        profile_id: identity.profile_id.clone(),
                                        state: RemoteSessionState::Failed,
                                        last_error: Some(error.to_string()),
                                        active_request_id: None,
                                    };
                                }
                            }
                            pending.notify_waiters();
                            return Err(error);
                        }
                    }
                }
            }
        }
    }

    #[cfg(test)]
    async fn take_reusable_executor(
        &self,
        identity: &RemoteSessionIdentity,
    ) -> Option<Arc<dyn RemoteSessionExecutor>> {
        let stale_session = {
            let mut sessions = self.sessions.lock().await;
            if let Some(session) = sessions.get(&identity.profile_id) {
                if session.identity.as_ref() == Some(identity) {
                    return session.executor.clone();
                }
            }
            sessions.remove(&identity.profile_id)
        };

        if let Some(executor) = stale_session.and_then(|session| session.executor) {
            executor.close().await;
        }
        None
    }
}

fn should_drop_executor_after_error(error: &RemoteSessionError) -> bool {
    matches!(
        error,
        RemoteSessionError::InvalidJson(_)
            | RemoteSessionError::Transport(_)
            | RemoteSessionError::Io(_)
            | RemoteSessionError::Timeout
            | RemoteSessionError::Closed
    )
}

struct RemoteSessionProcess {
    profile: RemoteHostProfile,
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    stderr: BufReader<ChildStderr>,
    _askpass: Option<PasswordAuthGuard>,
}

impl RemoteSessionProcess {
    async fn start(
        profile: &RemoteHostProfile,
        secret: Option<&RemoteConnectionSecret>,
    ) -> Result<Self, AppError> {
        let mut command = crate::remote::ssh::ssh_tokio_command();
        command.args(build_ssh_serve_args(profile));
        let askpass = configure_password_auth_for_tokio(profile, secret, &mut command)?;
        command.stdin(Stdio::piped());
        command.kill_on_drop(true);
        command.stdout(Stdio::piped());
        command.stderr(Stdio::piped());

        let mut child = command.spawn().map_err(|error| {
            AppError::Message(format!("Failed to start remote helper session: {error}"))
        })?;

        let stdin = child.stdin.take().ok_or_else(|| {
            AppError::Message("Remote helper session stdin unavailable".to_string())
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            AppError::Message("Remote helper session stdout unavailable".to_string())
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            AppError::Message("Remote helper session stderr unavailable".to_string())
        })?;

        Ok(Self {
            profile: profile.clone(),
            child,
            stdin,
            stdout: BufReader::new(stdout),
            stderr: BufReader::new(stderr),
            _askpass: askpass,
        })
    }

    async fn read_transport_error(&mut self, fallback: impl Into<String>) -> RemoteSessionError {
        let mut stderr = String::new();
        if tokio::time::timeout(
            Duration::from_millis(500),
            self.stderr.read_to_string(&mut stderr),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or(0)
            > 0
        {
            let stderr = stderr.trim();
            if !stderr.is_empty() {
                return RemoteSessionError::Transport(normalize_remote_stderr(
                    &self.profile,
                    stderr,
                ));
            }
        }

        RemoteSessionError::Io(fallback.into())
    }

    async fn execute_value(
        &mut self,
        request_id: &str,
        command: &[String],
    ) -> Result<RemoteSessionResponseLine, RemoteSessionError> {
        let mut request = build_session_request_line(request_id, command)?;
        request.push('\n');
        if let Err(error) = self.stdin.write_all(request.as_bytes()).await {
            return Err(self.read_transport_error(error.to_string()).await);
        }
        if let Err(error) = self.stdin.flush().await {
            return Err(self.read_transport_error(error.to_string()).await);
        }

        let mut line = String::new();
        let read = self
            .stdout
            .read_line(&mut line)
            .await
            .map_err(|error| RemoteSessionError::Io(error.to_string()))?;
        if read == 0 {
            return Err(self
                .read_transport_error("Remote helper session closed before returning a response")
                .await);
        }

        let response = parse_session_response_line(line.trim())?;
        if response.id != request_id {
            return Err(RemoteSessionError::Io(format!(
                "Remote session response id mismatch: expected {request_id}, got {}",
                response.id
            )));
        }
        Ok(response)
    }
}

impl RemoteSessionExecutor for Mutex<RemoteSessionProcess> {
    fn execute<'a>(
        &'a self,
        request_id: &'a str,
        command: &'a [String],
    ) -> Pin<
        Box<dyn Future<Output = Result<RemoteSessionResponseLine, RemoteSessionError>> + Send + 'a>,
    > {
        Box::pin(async move { self.lock().await.execute_value(request_id, command).await })
    }

    fn close<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let mut process = self.lock().await;
            let _ = process.child.kill().await;
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::sync::Notify;

    struct FakeExecutor {
        response: Result<Value, RemoteSessionError>,
        execute_count: Arc<AtomicUsize>,
        closed: Arc<AtomicBool>,
    }

    impl FakeExecutor {
        fn new(response: Value) -> Self {
            Self {
                response: Ok(response),
                execute_count: Arc::new(AtomicUsize::new(0)),
                closed: Arc::new(AtomicBool::new(false)),
            }
        }

        fn failing(error: RemoteSessionError) -> Self {
            Self {
                response: Err(error),
                execute_count: Arc::new(AtomicUsize::new(0)),
                closed: Arc::new(AtomicBool::new(false)),
            }
        }
    }

    impl RemoteSessionExecutor for FakeExecutor {
        fn execute<'a>(
            &'a self,
            _request_id: &'a str,
            _command: &'a [String],
        ) -> Pin<
            Box<
                dyn Future<Output = Result<RemoteSessionResponseLine, RemoteSessionError>>
                    + Send
                    + 'a,
            >,
        > {
            Box::pin(async move {
                self.execute_count.fetch_add(1, Ordering::SeqCst);
                let (data, error) = match self.response.clone() {
                    Ok(data) => (Some(data), None),
                    Err(RemoteSessionError::CommandFailed(error)) => (None, Some(error)),
                    Err(error) => return Err(error),
                };
                Ok(RemoteSessionResponseLine {
                    id: "test".into(),
                    ok: error.is_none(),
                    data,
                    error,
                    session_routing_running: None,
                })
            })
        }

        fn close<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
            Box::pin(async move {
                self.closed.store(true, Ordering::SeqCst);
            })
        }
    }

    struct BarrierStarter {
        starts: AtomicUsize,
        slow_started: Notify,
        release_slow: Notify,
        slow_executor: Arc<FakeExecutor>,
        fast_executor: Arc<FakeExecutor>,
    }

    impl BarrierStarter {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                starts: AtomicUsize::new(0),
                slow_started: Notify::new(),
                release_slow: Notify::new(),
                slow_executor: Arc::new(FakeExecutor::new(serde_json::json!({"host": "a"}))),
                fast_executor: Arc::new(FakeExecutor::new(serde_json::json!({"host": "b"}))),
            })
        }
    }

    impl RemoteSessionStarter for BarrierStarter {
        fn start<'a>(
            &'a self,
            profile: &'a RemoteHostProfile,
            _secret: Option<&'a RemoteConnectionSecret>,
        ) -> Pin<
            Box<dyn Future<Output = Result<Arc<dyn RemoteSessionExecutor>, AppError>> + Send + 'a>,
        > {
            Box::pin(async move {
                self.starts.fetch_add(1, Ordering::SeqCst);
                if profile.host == "slow.example.com" {
                    self.slow_started.notify_waiters();
                    self.release_slow.notified().await;
                    let executor: Arc<dyn RemoteSessionExecutor> = self.slow_executor.clone();
                    Ok(executor)
                } else {
                    let executor: Arc<dyn RemoteSessionExecutor> = self.fast_executor.clone();
                    Ok(executor)
                }
            })
        }
    }

    fn profile() -> RemoteHostProfile {
        RemoteHostProfile {
            id: "prod".to_string(),
            name: "Production".to_string(),
            host: "example.com".to_string(),
            port: 22,
            username: "ccswitch".to_string(),
            auth_method: crate::remote::types::RemoteAuthMethod::SshAgent,
            helper_path: "/usr/local/bin/cc-switch-helper".to_string(),
            created_at: 1,
            updated_at: 1,
        }
    }

    async fn advance_idle(seconds: u64) {
        // Poll the real reaper before and after advancing the virtual clock.
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(seconds)).await;
        tokio::task::yield_now().await;
    }

    #[tokio::test(start_paused = true)]
    async fn idle_session_closes_after_five_minutes_and_reconnects_on_demand() {
        let starter = BarrierStarter::new();
        let manager = RemoteSessionManager::with_starter(starter.clone());
        let request = || manager.execute_value(profile(), None, vec!["status".into()]);
        request().await.unwrap();
        advance_idle(299).await;
        assert_eq!(
            manager.status("prod").await.state,
            RemoteSessionState::Ready
        );
        assert!(!starter.fast_executor.closed.load(Ordering::SeqCst));
        advance_idle(6).await;
        assert!(starter.fast_executor.closed.load(Ordering::SeqCst));
        assert_eq!(manager.status("prod").await.state, RemoteSessionState::Idle);
        assert_eq!(starter.starts.load(Ordering::SeqCst), 1);
        request().await.unwrap();
        request().await.unwrap();
        assert_eq!(starter.starts.load(Ordering::SeqCst), 2);
        assert_eq!(
            manager.status("prod").await.state,
            RemoteSessionState::Ready
        );
    }

    #[tokio::test(start_paused = true)]
    async fn queued_work_is_protected_and_other_hosts_age_independently() {
        let manager = Arc::new(RemoteSessionManager::with_starter(BarrierStarter::new()));
        let other = RemoteHostProfile {
            id: "other".into(),
            ..profile()
        };
        manager.execute_value(other, None, vec![]).await.unwrap();
        let lease = manager
            .get_or_start_executor(&profile(), None)
            .await
            .unwrap();
        let activity = lease.activity.clone();
        let busy = activity.commands.lock().await;
        let second = manager.clone();
        let queued =
            tokio::spawn(async move { second.execute_value(profile(), None, vec![]).await });
        advance_idle(305).await;
        assert_eq!(activity.lock().in_flight, 2);
        assert_eq!(
            manager.status("other").await.state,
            RemoteSessionState::Idle
        );
        drop(lease);
        advance_idle(305).await;
        assert_eq!(activity.lock().in_flight, 1);
        drop(busy);
        queued.await.unwrap().unwrap();
        advance_idle(295).await;
        assert_eq!(
            manager.status("prod").await.state,
            RemoteSessionState::Ready
        );
        advance_idle(10).await;
        assert_eq!(manager.status("prod").await.state, RemoteSessionState::Idle);
    }

    #[tokio::test(start_paused = true)]
    async fn install_only_holds_an_existing_matching_generation() {
        let starter = BarrierStarter::new();
        let manager = RemoteSessionManager::with_starter(starter.clone());
        assert!(manager.hold_for_install(&profile(), None).await.is_none());
        assert_eq!(starter.starts.load(Ordering::SeqCst), 0);
        manager
            .execute_value(profile(), None, vec![])
            .await
            .unwrap();
        let install = manager.hold_for_install(&profile(), None).await.unwrap();
        advance_idle(305).await;
        assert!(!starter.fast_executor.closed.load(Ordering::SeqCst));
        let secret = RemoteConnectionSecret {
            password: Some("fixture".into()),
        };
        assert!(manager
            .hold_for_install(&profile(), Some(&secret))
            .await
            .is_none());
        manager
            .execute_value(profile(), Some(secret), vec![])
            .await
            .unwrap();
        advance_idle(250).await;
        drop(install);
        advance_idle(55).await;
        assert_eq!(manager.status("prod").await.state, RemoteSessionState::Idle);
        assert_eq!(starter.starts.load(Ordering::SeqCst), 2);
    }

    fn reply(state: &mut SessionActivityState, command: &[&str], json: &str) {
        let args = command.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        state.record_reply(&args, &parse_session_response_line(json).unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_session_owned_route_prevents_reaping_even_on_command_failure() {
        let activity = SessionActivity::default();
        let mut state = activity.lock();
        let deadline = state.idle_since + REMOTE_SESSION_IDLE_TIMEOUT;
        reply(
            &mut state,
            &["app-mode", "enter"],
            r#"{"id":"1","ok":false,"sessionRoutingRunning":true}"#,
        );
        assert!(!state.can_reap(deadline));
        reply(
            &mut state,
            &["routing-runtime", "status"],
            r#"{"id":"2","ok":true,"data":{"running":true},"sessionRoutingRunning":false}"#,
        );
        assert!(state.can_reap(deadline));
    }

    #[test]
    fn legacy_routes_survive_unrelated_commands_until_stopped() {
        let activity = SessionActivity::default();
        let mut state = activity.lock();
        let deadline = state.idle_since + REMOTE_SESSION_IDLE_TIMEOUT;
        let ok = r#"{"id":"1","ok":true}"#;
        for start in [
            &["routing-runtime", "start"][..],
            &["app-mode", "enter"],
            &["routing-config", "set-app", r#"{"enabled":true}"#],
        ] {
            reply(&mut state, start, ok);
            reply(&mut state, &["status"], ok);
            reply(
                &mut state,
                &["routing-config", "set-app", r#"{"enabled":false}"#],
                ok,
            );
            assert!(!state.can_reap(deadline));
            reply(&mut state, &["routing-runtime", "stop"], ok);
            assert!(state.can_reap(deadline));
        }
        reply(&mut state, &["routing-runtime", "daemon-start"], ok);
        assert!(state.can_reap(deadline));
    }

    #[tokio::test(start_paused = true)]
    async fn concurrent_device_flows_are_released_individually_or_expire() {
        let activity = SessionActivity::default();
        let mut state = activity.lock();
        let deadline = state.idle_since + REMOTE_SESSION_IDLE_TIMEOUT;
        let start = ["auth", "start-login", "codex_oauth", "-"];
        reply(
            &mut state,
            &start,
            r#"{"id":"1","ok":true,"data":{"device_code":"a","expires_in":600}}"#,
        );
        reply(
            &mut state,
            &start,
            r#"{"id":"2","ok":true,"data":{"device_code":"b","expires_in":900}}"#,
        );
        let poll = ["auth", "poll", "codex_oauth", "a", "-"];
        reply(&mut state, &poll, r#"{"id":"3","ok":true,"data":null}"#);
        assert_eq!(state.device_logins.len(), 2);
        reply(
            &mut state,
            &poll,
            r#"{"id":"4","ok":true,"data":{"id":"account"}}"#,
        );
        assert_eq!(state.device_logins.len(), 1);
        assert!(!state.can_reap(deadline));
        reply(
            &mut state,
            &["auth", "cancel", "codex_oauth", "b"],
            r#"{"id":"5","ok":true,"data":true}"#,
        );
        assert!(state.can_reap(deadline));
        reply(
            &mut state,
            &start,
            r#"{"id":"6","ok":true,"data":{"device_code":"c","expires_in":600}}"#,
        );
        assert!(!state.can_reap(deadline));
        let after_expiry = state.idle_since + Duration::from_secs(601);
        assert!(state.can_reap(after_expiry));
    }

    #[tokio::test]
    async fn concurrent_first_use_starts_only_one_executor_for_the_same_identity() {
        let starter = BarrierStarter::new();
        let manager = Arc::new(RemoteSessionManager::with_starter(starter.clone()));
        let slow_profile = RemoteHostProfile {
            host: "slow.example.com".to_string(),
            ..profile()
        };

        let first = tokio::spawn({
            let manager = manager.clone();
            let profile = slow_profile.clone();
            async move {
                manager
                    .execute_json::<Value>(profile, None, vec!["status".to_string()])
                    .await
            }
        });
        starter.slow_started.notified().await;
        let second = tokio::spawn({
            let manager = manager.clone();
            async move {
                manager
                    .execute_json::<Value>(slow_profile, None, vec!["status".to_string()])
                    .await
            }
        });
        tokio::task::yield_now().await;

        assert_eq!(starter.starts.load(Ordering::SeqCst), 1);
        starter.release_slow.notify_waiters();
        assert!(first.await.expect("first task").is_ok());
        assert!(second.await.expect("second task").is_ok());
        assert_eq!(starter.starts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn late_superseded_start_is_closed_without_overwriting_new_identity_or_status() {
        let starter = BarrierStarter::new();
        let manager = Arc::new(RemoteSessionManager::with_starter(starter.clone()));
        let old_profile = RemoteHostProfile {
            host: "slow.example.com".to_string(),
            ..profile()
        };
        let new_profile = RemoteHostProfile {
            host: "fast.example.com".to_string(),
            ..profile()
        };

        let old = tokio::spawn({
            let manager = manager.clone();
            async move {
                manager
                    .execute_json::<Value>(old_profile, None, vec!["old".to_string()])
                    .await
            }
        });
        starter.slow_started.notified().await;
        let new_value = manager
            .execute_json::<Value>(new_profile.clone(), None, vec!["new".to_string()])
            .await
            .expect("new identity must publish while old start is blocked");
        assert_eq!(new_value, serde_json::json!({"host": "b"}));

        starter.release_slow.notify_waiters();
        assert!(old.await.expect("old task").is_err());
        assert!(starter.slow_executor.closed.load(Ordering::SeqCst));
        assert!(!starter.fast_executor.closed.load(Ordering::SeqCst));
        assert_eq!(
            manager.status("prod").await.state,
            RemoteSessionState::Ready
        );

        let reused = manager
            .get_or_start_executor(&new_profile, None)
            .await
            .expect("new executor remains published");
        assert!(Arc::ptr_eq(
            &reused.executor,
            &(starter.fast_executor.clone() as Arc<_>)
        ));
    }

    #[test]
    fn transport_error_display_uses_user_facing_message_without_io_prefix() {
        let error = RemoteSessionError::Transport("远程主机密钥已变更".to_string());

        assert_eq!(error.to_string(), "远程主机密钥已变更");
    }

    /// 按顺序返回预设 executor 的启动器：第一次坏、第二次好，用来验证重启。
    struct ScriptedStarter {
        starts: AtomicUsize,
        executors: Vec<Arc<FakeExecutor>>,
    }

    impl ScriptedStarter {
        fn new(executors: Vec<Arc<FakeExecutor>>) -> Arc<Self> {
            Arc::new(Self {
                starts: AtomicUsize::new(0),
                executors,
            })
        }
    }

    impl RemoteSessionStarter for ScriptedStarter {
        fn start<'a>(
            &'a self,
            _profile: &'a RemoteHostProfile,
            _secret: Option<&'a RemoteConnectionSecret>,
        ) -> Pin<
            Box<dyn Future<Output = Result<Arc<dyn RemoteSessionExecutor>, AppError>> + Send + 'a>,
        > {
            Box::pin(async move {
                let index = self.starts.fetch_add(1, Ordering::SeqCst);
                let executor = self
                    .executors
                    .get(index.min(self.executors.len() - 1))
                    .expect("scripted executor")
                    .clone();
                let executor: Arc<dyn RemoteSessionExecutor> = executor;
                Ok(executor)
            })
        }
    }

    fn failed_session_state() -> ManagedRemoteSession {
        ManagedRemoteSession {
            identity: Some(RemoteSessionIdentity::new(&profile(), None)),
            generation: 3,
            status: RemoteSessionStatus {
                profile_id: "prod".to_string(),
                state: RemoteSessionState::Failed,
                last_error: Some("远程传输已中断".to_string()),
                active_request_id: None,
            },
            executor: None,
            pending: None,
            activity: Arc::default(),
        }
    }

    /// v4.0.5 在真实主机上 panic 的现场：identity 还在，但 executor 与 pending 都是空。
    /// 这里必须重启会话，而不是 `unreachable!()`。
    #[tokio::test]
    async fn session_without_executor_or_pending_restarts_instead_of_panicking() {
        let executor = Arc::new(FakeExecutor::new(serde_json::json!({"host": "restarted"})));
        let starter = ScriptedStarter::new(vec![executor.clone()]);
        let manager = RemoteSessionManager::with_starter(starter.clone());
        manager
            .sessions
            .lock()
            .await
            .insert("prod".to_string(), failed_session_state());

        let value: Value = manager
            .execute_json(profile(), None, vec!["status".to_string()])
            .await
            .expect("poisoned session must restart, not panic");

        assert_eq!(value, serde_json::json!({"host": "restarted"}));
        assert_eq!(starter.starts.load(Ordering::SeqCst), 1);
        assert_eq!(executor.execute_count.load(Ordering::SeqCst), 1);
    }

    /// 传输层错误仍然丢掉坏会话（并关掉它的 ssh 进程），但下一次命令必须能重新连上。
    #[tokio::test]
    async fn transport_failure_drops_executor_and_next_command_restarts_the_session() {
        let broken = Arc::new(FakeExecutor::failing(RemoteSessionError::Transport(
            "远程主机连接中断".to_string(),
        )));
        let healthy = Arc::new(FakeExecutor::new(serde_json::json!({"host": "b"})));
        let starter = ScriptedStarter::new(vec![broken.clone(), healthy.clone()]);
        let manager = RemoteSessionManager::with_starter(starter.clone());

        let first = manager
            .execute_json::<Value>(profile(), None, vec!["status".to_string()])
            .await;
        assert!(first.is_err());
        assert!(
            broken.closed.load(Ordering::SeqCst),
            "丢掉的会话必须关掉 ssh 进程"
        );

        let second: Value = manager
            .execute_json(profile(), None, vec!["status".to_string()])
            .await
            .expect("next command must reconnect");
        assert_eq!(second, serde_json::json!({"host": "b"}));
        assert_eq!(starter.starts.load(Ordering::SeqCst), 2);
        assert_eq!(healthy.execute_count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn execute_json_reuses_existing_executor() {
        let manager = RemoteSessionManager::default();
        let executor = Arc::new(FakeExecutor::new(serde_json::json!({"value": 42})));
        manager.sessions.lock().await.insert(
            "prod".to_string(),
            ManagedRemoteSession {
                identity: Some(RemoteSessionIdentity::new(&profile(), None)),
                generation: 1,
                status: RemoteSessionStatus {
                    profile_id: "prod".to_string(),
                    state: RemoteSessionState::Ready,
                    last_error: None,
                    active_request_id: None,
                },
                executor: Some(executor.clone()),
                pending: None,
                activity: Arc::default(),
            },
        );

        let value: Value = manager
            .execute_json(profile(), None, vec!["status".to_string()])
            .await
            .expect("session value");

        assert_eq!(value, serde_json::json!({"value": 42}));
        assert_eq!(executor.execute_count.load(Ordering::SeqCst), 1);
        assert_eq!(
            manager.status("prod").await.state,
            RemoteSessionState::Ready
        );
    }

    #[tokio::test]
    async fn ok_without_data_deserializes_as_unit() {
        let manager = RemoteSessionManager::default();
        let executor = Arc::new(FakeExecutor::new(Value::Null));
        manager.sessions.lock().await.insert(
            "prod".to_string(),
            ManagedRemoteSession {
                identity: Some(RemoteSessionIdentity::new(&profile(), None)),
                generation: 1,
                status: RemoteSessionStatus {
                    profile_id: "prod".to_string(),
                    state: RemoteSessionState::Ready,
                    last_error: None,
                    active_request_id: None,
                },
                executor: Some(executor.clone()),
                pending: None,
                activity: Arc::default(),
            },
        );

        manager
            .execute_json::<()>(
                profile(),
                None,
                vec![
                    "routing-config".to_string(),
                    "auto-failover".to_string(),
                    "set".to_string(),
                ],
            )
            .await
            .expect("unit command should accept ok without data");

        assert_eq!(executor.execute_count.load(Ordering::SeqCst), 1);
        assert_eq!(
            manager.status("prod").await.state,
            RemoteSessionState::Ready
        );
    }

    #[tokio::test]
    async fn close_existing_session_closes_executor() {
        let manager = RemoteSessionManager::default();
        let executor = Arc::new(FakeExecutor::new(Value::Null));
        manager.sessions.lock().await.insert(
            "prod".to_string(),
            ManagedRemoteSession {
                identity: Some(RemoteSessionIdentity::new(&profile(), None)),
                generation: 1,
                status: RemoteSessionStatus {
                    profile_id: "prod".to_string(),
                    state: RemoteSessionState::Ready,
                    last_error: None,
                    active_request_id: None,
                },
                executor: Some(executor.clone()),
                pending: None,
                activity: Arc::default(),
            },
        );

        assert!(manager.close("prod").await);
        assert!(executor.closed.load(Ordering::SeqCst));
        assert_eq!(manager.status("prod").await.state, RemoteSessionState::Idle);
    }

    #[tokio::test]
    async fn command_failed_error_preserves_executor() {
        let manager = RemoteSessionManager::default();
        let executor = Arc::new(FakeExecutor::failing(RemoteSessionError::CommandFailed(
            RemoteCommandError {
                code: "tools_lifecycle_failed".to_string(),
                message: "npm failed".to_string(),
            },
        )));
        manager.sessions.lock().await.insert(
            "prod".to_string(),
            ManagedRemoteSession {
                identity: Some(RemoteSessionIdentity::new(&profile(), None)),
                generation: 1,
                status: RemoteSessionStatus {
                    profile_id: "prod".to_string(),
                    state: RemoteSessionState::Ready,
                    last_error: None,
                    active_request_id: None,
                },
                executor: Some(executor.clone()),
                pending: None,
                activity: Arc::default(),
            },
        );

        let error = manager
            .execute_json::<Value>(profile(), None, vec!["tools".to_string()])
            .await
            .expect_err("command failure should surface");

        assert!(error.to_string().contains("tools_lifecycle_failed"));
        assert_eq!(
            manager.status("prod").await.state,
            RemoteSessionState::Failed
        );

        assert!(manager.close("prod").await);
        assert!(executor.closed.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn install_completion_for_old_identity_preserves_new_session() {
        let manager = RemoteSessionManager::default();
        let executor = Arc::new(FakeExecutor::new(Value::Null));
        let original = profile();
        let mut current = original.clone();
        current.host = "new-host.example.com".into();
        manager.sessions.lock().await.insert(
            current.id.clone(),
            ManagedRemoteSession {
                identity: Some(RemoteSessionIdentity::new(&current, None)),
                generation: 1,
                status: RemoteSessionStatus {
                    profile_id: current.id.clone(),
                    state: RemoteSessionState::Ready,
                    last_error: None,
                    active_request_id: None,
                },
                executor: Some(executor.clone()),
                pending: None,
                activity: Arc::default(),
            },
        );
        assert!(!manager.close_for_identity(&original, None).await);
        assert!(!executor.closed.load(Ordering::SeqCst));
        assert_eq!(
            manager.status(&current.id).await.state,
            RemoteSessionState::Ready
        );
        assert!(manager.close_for_identity(&current, None).await);
        assert!(executor.closed.load(Ordering::SeqCst));
    }

    #[test]
    fn connection_identity_covers_every_ssh_input_without_storing_the_password() {
        let original_profile = profile();
        let original_secret = RemoteConnectionSecret {
            password: Some("old-password".to_string()),
        };
        let original = RemoteSessionIdentity::new(&original_profile, Some(&original_secret));

        let renamed = RemoteHostProfile {
            name: "Renamed".to_string(),
            updated_at: 2,
            ..original_profile.clone()
        };
        assert_eq!(
            original,
            RemoteSessionIdentity::new(&renamed, Some(&original_secret))
        );

        let mut variants = Vec::new();
        variants.push(RemoteHostProfile {
            host: "other.example.com".to_string(),
            ..original_profile.clone()
        });
        variants.push(RemoteHostProfile {
            port: 2222,
            ..original_profile.clone()
        });
        variants.push(RemoteHostProfile {
            username: "other-user".to_string(),
            ..original_profile.clone()
        });
        variants.push(RemoteHostProfile {
            helper_path: "/opt/cc-switch-remote-helper".to_string(),
            ..original_profile.clone()
        });
        variants.push(RemoteHostProfile {
            auth_method: crate::remote::types::RemoteAuthMethod::KeyFile {
                path: "/tmp/id_ed25519".to_string(),
            },
            ..original_profile.clone()
        });
        for variant in variants {
            assert_ne!(
                original,
                RemoteSessionIdentity::new(&variant, Some(&original_secret))
            );
        }

        let changed_secret = RemoteConnectionSecret {
            password: Some("new-password".to_string()),
        };
        assert_ne!(
            original,
            RemoteSessionIdentity::new(&original_profile, Some(&changed_secret))
        );
        assert!(!format!("{original:?}").contains("old-password"));
    }

    #[tokio::test]
    async fn changed_connection_identity_closes_and_removes_the_old_executor() {
        let manager = RemoteSessionManager::default();
        let executor = Arc::new(FakeExecutor::new(Value::Null));
        let original_profile = profile();
        manager.sessions.lock().await.insert(
            original_profile.id.clone(),
            ManagedRemoteSession {
                identity: Some(RemoteSessionIdentity::new(&original_profile, None)),
                generation: 1,
                status: RemoteSessionStatus {
                    profile_id: original_profile.id.clone(),
                    state: RemoteSessionState::Ready,
                    last_error: None,
                    active_request_id: None,
                },
                executor: Some(executor.clone()),
                pending: None,
                activity: Arc::default(),
            },
        );
        let changed_profile = RemoteHostProfile {
            host: "replacement.example.com".to_string(),
            ..original_profile
        };

        let reusable = manager
            .take_reusable_executor(&RemoteSessionIdentity::new(&changed_profile, None))
            .await;

        assert!(reusable.is_none());
        assert!(executor.closed.load(Ordering::SeqCst));
        assert_eq!(manager.status("prod").await.state, RemoteSessionState::Idle);
    }

    #[tokio::test]
    async fn equivalent_connection_identity_reuses_the_executor() {
        let manager = RemoteSessionManager::default();
        let executor = Arc::new(FakeExecutor::new(Value::Null));
        let original_profile = profile();
        manager.sessions.lock().await.insert(
            original_profile.id.clone(),
            ManagedRemoteSession {
                identity: Some(RemoteSessionIdentity::new(&original_profile, None)),
                generation: 1,
                status: RemoteSessionStatus {
                    profile_id: original_profile.id.clone(),
                    state: RemoteSessionState::Ready,
                    last_error: None,
                    active_request_id: None,
                },
                executor: Some(executor.clone()),
                pending: None,
                activity: Arc::default(),
            },
        );
        let equivalent_profile = RemoteHostProfile {
            name: "Renamed only".to_string(),
            updated_at: 9,
            ..original_profile
        };

        let reusable = manager
            .take_reusable_executor(&RemoteSessionIdentity::new(&equivalent_profile, None))
            .await;

        assert!(reusable.is_some());
        assert!(!executor.closed.load(Ordering::SeqCst));
    }
}
