//! Browser sign-in to Onde Inference, as a ready-made [`AuthProvider`].
//!
//! The alternative to pasting `app-id:app-secret` into a terminal, and the only sign-in an
//! editor without terminal auth (Android Studio) can start. The agent opens
//! ondeinference.com/connect, the person signs in, picks an org and an app and presses
//! Connect, and a one-time code comes back to a loopback listener here. PKCE (RFC 7636) proves
//! the code belongs to this process, so the app key never travels in a URL: it is swapped for
//! the code at onde-cloud's `POST /v1/cli/token`.
//!
//! A product returns [`OndeSignIn::new`] from [`Profile::auth`](crate::Profile::auth). The
//! agent's name, display name and environment come from its [`AgentInfo`]. The key lands in the
//! same `env` file `--setup` writes, so a key from the browser, from `--setup` or from
//! `ONDE_API_KEY` all reach the model the same way.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::time::{Duration, Instant};

use agent_client_protocol::schema::v1::{
    AuthMethod, AuthMethodAgent, CompleteElicitationNotification, CreateElicitationRequest,
    CreateElicitationResponse, ElicitationAction, ElicitationRequestScope, ElicitationUrlMode,
    ErrorCode, RequestId,
};
use agent_client_protocol::{Client, ConnectionTo};
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::AgentInfo;
use crate::auth::{AuthCtx, AuthProvider};
use crate::cli;
use crate::llm::{DEFAULT_BASE_URL, LlmConfig};

/// The id of the auth method, as the client sends it in `authenticate`.
pub const ONDE_SIGN_IN_METHOD_ID: &str = "onde";

/// How long to hold the loopback listener open waiting for the browser. The code itself lives
/// five minutes server-side from the moment Connect is pressed.
const CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);

const DEFAULT_WEB_URL: &str = "https://ondeinference.com";

/// Where the connect page lives: `ONDE_WEB_URL`, else ondeinference.com.
fn web_base() -> String {
    env_url("ONDE_WEB_URL").unwrap_or_else(|| DEFAULT_WEB_URL.to_string())
}

/// The inference API root, the same one chat requests go to. It carries the `/v1`.
fn cloud_base(info: &AgentInfo) -> String {
    env_url(&info.env.var("BASE_URL"))
        .or_else(|| env_url("ONDE_BASE_URL"))
        .unwrap_or_else(|| DEFAULT_BASE_URL.to_string())
}

fn env_url(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|url| url.trim().trim_end_matches('/').to_string())
        .filter(|url| !url.is_empty())
}

/// Browser sign-in to Onde Inference for one agent.
#[derive(Clone)]
pub struct OndeSignIn {
    info: AgentInfo,
    logo: Option<&'static [u8]>,
    terminal_hint: String,
}

impl OndeSignIn {
    /// A sign-in for the agent `info` describes. The terminal fallback named in errors is
    /// `<name> --setup`.
    pub fn new(info: AgentInfo) -> Self {
        Self {
            terminal_hint: format!("{} --setup", info.name),
            info,
            logo: None,
        }
    }

    /// A PNG shown on the page the browser lands on after the redirect. It is inlined, so the
    /// page fetches nothing.
    pub fn logo_png(mut self, png: &'static [u8]) -> Self {
        self.logo = Some(png);
        self
    }

    /// The command named in errors as the way to sign in from a terminal, without the
    /// backticks. Defaults to `<name> --setup`.
    pub fn terminal_hint(mut self, command: &str) -> Self {
        self.terminal_hint = command.to_string();
        self
    }

    /// The browser sign-in from a terminal, for a `--login` flag. The URL is printed as well
    /// as opened, for ssh and headless boxes where the browser is somewhere else.
    pub async fn login_in_terminal(&self) -> anyhow::Result<()> {
        let flow = begin(&self.info).map_err(anyhow::Error::msg)?;
        let url = flow.authorize_url().to_string();
        println!("Opening your browser to sign in to Onde Inference.");
        println!("If it doesn't open, visit:\n\n  {url}\n");
        if !open_browser(&url) {
            println!("(No browser could be launched from here.)");
        }
        println!("Waiting for you to connect an app…");
        let grant = self.complete(flow).await.map_err(anyhow::Error::msg)?;
        println!("Connected {}. You're all set.", grant.describe());
        Ok(())
    }

    async fn complete(&self, flow: Flow) -> Result<Grant, String> {
        let this = self.clone();
        complete_loopback(
            flow,
            self.info.display_name,
            self.logo,
            move |grant| match this.info.env.config_dir() {
                Some(dir) => save_grant_in(&dir, &this.info, grant)
                    .map_err(|error| format!("could not store the sign-in: {error}")),
                None => Err("no config directory available".to_string()),
            },
        )
        .await
    }

    fn error(&self, reason: &str) -> agent_client_protocol::Error {
        // Clients such as Zed put their own "Sign-in did not complete:" in front of this.
        agent_client_protocol::Error::new(
            ErrorCode::InternalError.into(),
            format!(
                "{}. Try again, or run `{}` in a terminal.",
                capitalize(reason),
                self.terminal_hint
            ),
        )
    }

    /// The sign-in with the client showing the page, as a URL elicitation, so the user sees
    /// where they are sent and the client opens it, which also works where this process
    /// cannot launch a browser. Declining ends the sign-in; a client that fails the request
    /// gets a browser opened from here.
    async fn sign_in_via_client(
        &self,
        connection: &ConnectionTo<Client>,
        request_id: RequestId,
        flow: Flow,
    ) -> Result<Grant, String> {
        let url = flow.authorize_url().to_string();
        let elicitation_id = random_token()?;
        tracing::info!("authenticate: asking the client to open {url}");
        let ask = connection
            .send_request(CreateElicitationRequest::new(
                ElicitationUrlMode::new(
                    ElicitationRequestScope::new(request_id),
                    elicitation_id.clone(),
                    url.clone(),
                ),
                format!(
                    "Sign in to Onde Inference in your browser and pick an app for {}.",
                    self.info.display_name
                ),
            ))
            .block_task();
        let signing_in = self.complete(flow);
        tokio::pin!(signing_in);

        // The page can be finished before the client gets round to answering.
        enum First {
            Answer(agent_client_protocol::Result<CreateElicitationResponse>),
            SignedIn(Result<Grant, String>),
        }
        let first = tokio::select! {
            answer = ask => First::Answer(answer),
            result = &mut signing_in => First::SignedIn(result),
        };
        let result = match first {
            First::SignedIn(result) => result,
            First::Answer(Ok(response)) => match response.action {
                ElicitationAction::Accept(_) => signing_in.await,
                _ => Err("the sign-in page was not opened".to_string()),
            },
            First::Answer(Err(reason)) => {
                tracing::warn!("authenticate: the client could not show the page ({reason})");
                if !open_browser(&url) {
                    tracing::warn!("authenticate: no browser could be launched");
                }
                signing_in.await
            }
        };
        if result.is_ok()
            && let Err(reason) =
                connection.send_notification(CompleteElicitationNotification::new(elicitation_id))
        {
            tracing::debug!("authenticate: could not tell the client it finished ({reason})");
        }
        result
    }
}

#[async_trait]
impl AuthProvider for OndeSignIn {
    fn method(&self) -> AuthMethod {
        AuthMethod::Agent(
            AuthMethodAgent::new(ONDE_SIGN_IN_METHOD_ID, "Sign in with Onde")
                .description("Opens ondeinference.com in your browser to pick an app."),
        )
    }

    fn llm_config(&self) -> Option<LlmConfig> {
        // Environment, `env` file and `--setup` all keep working.
        Some(LlmConfig::from_env(&self.info.env)).filter(|config| config.api_key.is_some())
    }

    async fn authenticate(&self, ctx: AuthCtx<'_>) -> agent_client_protocol::Result<()> {
        // A working key clears the gate without sending anyone to a browser they didn't ask for.
        if let Some(config) = self.llm_config()
            && key_is_valid(&config).await
        {
            tracing::info!("authenticate: the stored key is still valid");
            return Ok(());
        }

        let flow = begin(&self.info).map_err(|reason| self.error(&reason))?;
        let outcome = if ctx.client_offers_url_elicitation() {
            self.sign_in_via_client(ctx.connection, ctx.request_id, flow)
                .await
        } else {
            tracing::info!(
                "authenticate: opening the browser at {}",
                flow.authorize_url()
            );
            if !open_browser(flow.authorize_url()) {
                tracing::warn!("authenticate: no browser could be launched");
            }
            self.complete(flow).await
        };
        match outcome {
            Ok(grant) => {
                tracing::info!("authenticate: connected {}", grant.describe());
                Ok(())
            }
            Err(reason) => Err(self.error(&reason)),
        }
    }

    async fn logout(&self) -> anyhow::Result<()> {
        forget(&self.info)
    }
}

/// What onde-cloud hands over for a one-time code.
#[derive(Debug, Clone, Deserialize)]
struct Grant {
    /// The app key, `app-id:app-secret`. The answer also carries the user's Onde session
    /// token, which an agent has no use for and so never reads or stores.
    key: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    org: Option<Named>,
    #[serde(default)]
    app: Option<Named>,
    /// The models the app may use; empty means every model.
    #[serde(default)]
    cloud_models: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
struct Named {
    id: String,
    name: String,
}

impl Grant {
    /// "you@example.com (app My App)", for the terminal and the log.
    fn describe(&self) -> String {
        let who = self.email.as_deref().unwrap_or("an Onde account");
        match &self.app {
            Some(app) => format!("{who} (app {})", app.name),
            None => who.to_string(),
        }
    }
}

/// An authorization in flight: the URL to send the browser to, and what is needed to redeem
/// the code that comes back.
struct Flow {
    authorize_url: String,
    redirect_uri: String,
    token_url: String,
    verifier: String,
    state: String,
    listener: TcpListener,
}

impl Flow {
    /// The URL the person needs to visit. Worth printing even when it was opened here: the
    /// browser launched is not always the one they are signed in to.
    fn authorize_url(&self) -> &str {
        &self.authorize_url
    }
}

/// Start a loopback authorization on a port the system picks (RFC 8252 §7.3).
fn begin(info: &AgentInfo) -> Result<Flow, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|error| format!("could not open a local port for the sign-in: {error}"))?;
    build_flow(
        &web_base(),
        &format!("{}/cli/token", cloud_base(info)),
        info.name,
        listener,
    )
}

fn build_flow(
    web: &str,
    token_url: &str,
    client: &str,
    listener: TcpListener,
) -> Result<Flow, String> {
    let port = listener
        .local_addr()
        .map_err(|error| format!("could not read the local port: {error}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let verifier = random_token()?;
    let state = random_token()?;
    let authorize_url = format!(
        "{web}/connect?redirect_uri={}&state={}&code_challenge={}&client={}",
        percent_encode(&redirect_uri),
        percent_encode(&state),
        percent_encode(&code_challenge(&verifier)),
        percent_encode(client),
    );
    Ok(Flow {
        authorize_url,
        redirect_uri,
        token_url: token_url.to_string(),
        verifier,
        state,
        listener,
    })
}

/// Hand the URL to the platform's browser. Best effort: a headless box has nothing to open,
/// and the URL can still be visited by hand.
///
/// iOS and Android have no `open` or `xdg-open` to shell out to; a host there opens the page
/// itself (`ed-acp-tauri` does, through URL elicitation), so this reports that nothing was
/// opened.
#[cfg(any(target_os = "ios", target_os = "android"))]
fn open_browser(_url: &str) -> bool {
    false
}

/// See the mobile variant above.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn open_browser(url: &str) -> bool {
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(url);
        command
    };
    #[cfg(target_os = "windows")]
    let mut command = {
        // `start` is a cmd builtin, and its first quoted argument is the window title.
        let mut command = std::process::Command::new("cmd");
        command.args(["/C", "start", "", url]);
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(url);
        command
    };
    command
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Wait for the browser, swap the code for the grant and hand it to `store`. The tab is
/// answered only once `store` has settled, so it never reports a connection that failed.
async fn complete_loopback(
    flow: Flow,
    display_name: &str,
    logo: Option<&'static [u8]>,
    store: impl FnOnce(&Grant) -> Result<(), String>,
) -> Result<Grant, String> {
    complete_loopback_within(flow, CALLBACK_TIMEOUT, display_name, logo, store).await
}

async fn complete_loopback_within(
    flow: Flow,
    timeout: Duration,
    display_name: &str,
    logo: Option<&'static [u8]>,
    store: impl FnOnce(&Grant) -> Result<(), String>,
) -> Result<Grant, String> {
    let Flow {
        redirect_uri,
        token_url,
        verifier,
        state,
        listener,
        ..
    } = flow;
    // The wait is minutes long, so it must not sit on an async worker.
    let (code, mut stream) =
        tokio::task::spawn_blocking(move || wait_for_code(listener, &state, timeout, logo))
            .await
            .map_err(|error| format!("sign-in was interrupted: {error}"))??;

    let result = match exchange(&token_url, &code, &verifier, &redirect_uri).await {
        Ok(grant) => store(&grant).map(|()| grant),
        Err(reason) => Err(reason),
    };
    match &result {
        Ok(_) => respond(
            &mut stream,
            logo,
            &format!("Connected to {}", escape_html(display_name)),
            "You can close this tab.",
        ),
        Err(_) => respond(
            &mut stream,
            logo,
            "Sign-in did not complete",
            "Go back to your editor or terminal and try again.",
        ),
    }
    result
}

/// Accept connections until one carries our callback. Anything else on the port (a favicon
/// request, a probe) is answered and ignored. The matching connection is returned unanswered,
/// for the caller to respond to once the code has been redeemed.
fn wait_for_code(
    listener: TcpListener,
    expected_state: &str,
    timeout: Duration,
    logo: Option<&'static [u8]>,
) -> Result<(String, std::net::TcpStream), String> {
    let deadline = Instant::now() + timeout;
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("could not watch for the browser: {error}"))?;

    'connections: loop {
        if Instant::now() >= deadline {
            return Err("timed out waiting for the browser".to_string());
        }
        let mut stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            Err(error) => return Err(format!("could not accept the browser: {error}")),
        };
        stream
            .set_nonblocking(false)
            .map_err(|error| format!("could not read the browser callback: {error}"))?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        stream
            .set_read_timeout(Some(
                remaining.clamp(Duration::from_millis(1), Duration::from_secs(5)),
            ))
            .map_err(|error| format!("could not read the browser callback: {error}"))?;

        // Read through the end of the request line; one read may return part of it.
        let mut buffer = [0_u8; 4096];
        let mut read = 0;
        while read < buffer.len() {
            match stream.read(&mut buffer[read..]) {
                Ok(0) => break,
                Ok(count) => {
                    read += count;
                    if buffer[..read].windows(2).any(|window| window == b"\r\n") {
                        break;
                    }
                }
                Err(error) => {
                    tracing::debug!("could not read a browser callback: {error}");
                    respond(&mut stream, logo, "Nothing to do here", "");
                    continue 'connections;
                }
            }
        }
        let request = String::from_utf8_lossy(&buffer[..read]);
        let Some(target) = request
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
        else {
            respond(&mut stream, logo, "Nothing to do here", "");
            continue;
        };
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        if path != "/callback" {
            respond(&mut stream, logo, "Nothing to do here", "");
            continue;
        }
        let (mut code, mut state, mut error) = (None, None, None);
        for (key, value) in parse_query(query) {
            match key.as_str() {
                "code" => code = Some(value),
                "state" => state = Some(value),
                "error" => error = Some(value),
                _ => {}
            }
        }
        // The state proves this callback answers the flow started here, not a link someone
        // else sent to this browser. A cancel carries it too.
        if state.as_deref() != Some(expected_state) {
            respond(
                &mut stream,
                logo,
                "Sign-in didn't match",
                "That sign-in was not started by this agent.",
            );
            return Err("the sign-in response did not match this request".to_string());
        }
        if let Some(error) = error {
            respond(
                &mut stream,
                logo,
                "Sign-in cancelled",
                "You can close this tab.",
            );
            return Err(format!("sign-in was declined ({error})"));
        }
        let Some(code) = code else {
            respond(&mut stream, logo, "Nothing to do here", "");
            continue;
        };
        return Ok((code, stream));
    }
}

/// Trade the one-time code and its verifier for the grant.
async fn exchange(
    token_url: &str,
    code: &str,
    verifier: &str,
    redirect_uri: &str,
) -> Result<Grant, String> {
    let response = reqwest::Client::new()
        .post(token_url)
        .json(&serde_json::json!({
            "code": code,
            "code_verifier": verifier,
            "redirect_uri": redirect_uri,
        }))
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|error| format!("could not reach Onde Inference: {}", error.without_url()))?;
    let status = response.status();
    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|_| format!("unexpected response from Onde Inference ({status})"))?;
    if !status.is_success() {
        // OAuth-style error bodies: `{"error":…,"error_description":…}`.
        let detail = body
            .get("error_description")
            .or_else(|| body.get("error"))
            .and_then(|value| value.as_str())
            .unwrap_or("the code could not be exchanged");
        return Err(format!("sign-in failed: {detail}"));
    }
    let grant: Grant = serde_json::from_value(body)
        .map_err(|error| format!("unexpected response from Onde Inference: {error}"))?;
    if grant.key.trim().is_empty() {
        return Err("Onde Inference returned no key".to_string());
    }
    Ok(grant)
}

/// Whether the endpoint accepts the key. `GET /models` checks it without running a model, so
/// a model whose upstream is down doesn't make a good key look bad.
async fn key_is_valid(config: &LlmConfig) -> bool {
    let Some(key) = &config.api_key else {
        return false;
    };
    match reqwest::Client::new()
        .get(format!("{}/models", config.base_url))
        .bearer_auth(key)
        .timeout(Duration::from_secs(15))
        .send()
        .await
    {
        Ok(response) => response.status().is_success(),
        Err(error) => {
            tracing::warn!(
                "authenticate: could not verify the stored key ({})",
                error.without_url()
            );
            false
        }
    }
}

/// The model to store: `preferred` when the app may use it, else the app's first model.
fn pick_model(grant: &Grant, preferred: &str) -> String {
    match grant.cloud_models.first() {
        Some(first) if !grant.cloud_models.iter().any(|model| model == preferred) => first.clone(),
        _ => preferred.to_string(),
    }
}

/// Store the grant in `dir`: the key in the `env` file, next to whatever else it holds, and
/// who signed in in `session.json`. Both readable by the owner only.
fn save_grant_in(dir: &Path, info: &AgentInfo, grant: &Grant) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let env_path = dir.join("env");
    let existing = std::fs::read_to_string(&env_path).unwrap_or_default();
    let vars = [
        (info.env.var("PROVIDER"), "onde".to_string()),
        ("ONDE_API_KEY".to_string(), grant.key.clone()),
        (
            info.env.var("MODEL"),
            pick_model(grant, info.env.default_model),
        ),
    ];
    // `with_vars` replaces `NAME=` lines only; drop hand-written `NAME = value` ones first.
    let names: Vec<&str> = vars.iter().map(|(name, _)| name.as_str()).collect();
    let kept = without_vars(&existing, &names);
    write_private(&env_path, &cli::with_vars(&kept, &vars))?;
    let session = serde_json::json!({
        "email": grant.email,
        "org": grant.org,
        "app": grant.app,
    });
    write_private(&dir.join("session.json"), &session.to_string())
}

/// The variables a sign-out removes: the keys, and the provider and model a sign-in or
/// `--setup` stored alongside them.
fn session_vars(info: &AgentInfo) -> [String; 4] {
    [
        "ONDE_API_KEY".to_string(),
        "OPENAI_API_KEY".to_string(),
        info.env.var("PROVIDER"),
        info.env.var("MODEL"),
    ]
}

/// Remove a stored sign-in from every `env` file the agent loads, and `session.json`, keeping
/// any other line.
fn forget(info: &AgentInfo) -> anyhow::Result<()> {
    let names = session_vars(info);
    forget_in(&info.env.config_file_candidates(), &names)?;
    if let Some(dir) = info.env.config_dir() {
        remove_if_present(&dir.join("session.json"))?;
    }
    Ok(())
}

fn forget_in(env_files: &[std::path::PathBuf], names: &[String]) -> std::io::Result<()> {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    for path in env_files {
        if let Ok(existing) = std::fs::read_to_string(path) {
            let rest = without_vars(&existing, &names);
            if rest.trim().is_empty() {
                remove_if_present(path)?;
            } else {
                write_private(path, &rest)?;
            }
        }
    }
    Ok(())
}

fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// `env` file content without the lines that set any of `names`. Lines are read the way
/// `LlmEnv` loads them, so a hand-written `NAME = value` is removed too.
fn without_vars(existing: &str, names: &[&str]) -> String {
    let mut out = existing
        .lines()
        .filter(|line| {
            let line = line.trim();
            let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
            !line
                .split_once('=')
                .is_some_and(|(key, _)| names.contains(&key.trim()))
        })
        .collect::<Vec<_>>()
        .join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Write `contents` to `path`, created with mode 0600 so a key is never readable by others,
/// not even briefly.
fn write_private(path: &Path, contents: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        // `mode` only applies on creation; an older file may be wider.
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file
    };
    #[cfg(not(unix))]
    let mut file = std::fs::File::create(path)?;
    file.write_all(contents.as_bytes())
}

/// `text` with its first character uppercased.
fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The page the browser lands on. Self-contained, because it is served from the loopback
/// address and must not fetch anything. `title` and `hint` are escaped by the caller.
fn page(logo: Option<&[u8]>, title: &str, hint: &str) -> String {
    let logo = logo
        .map(|png| {
            format!(
                "<img src=\"data:image/png;base64,{}\" alt=\"\" width=\"40\" height=\"40\">",
                STANDARD.encode(png)
            )
        })
        .unwrap_or_default();
    let hint = if hint.is_empty() {
        String::new()
    } else {
        format!("<p>{hint}</p>")
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{title}</title><style>\
         :root{{color-scheme:light dark}}\
         body{{margin:0;height:100vh;display:flex;align-items:center;justify-content:center;\
         font-family:-apple-system,BlinkMacSystemFont,\"Segoe UI\",Roboto,sans-serif}}\
         main{{display:flex;flex-direction:column;align-items:center;text-align:center;\
         padding:0 24px}}\
         img{{border-radius:9px;opacity:.8;margin-bottom:16px}}\
         h1{{margin:0;font-size:16px;font-weight:500}}\
         p{{margin:6px 0 0;font-size:13px;opacity:.65}}\
         </style></head><body><main>{logo}<h1>{title}</h1>{hint}</main></body></html>"
    )
}

fn respond(stream: &mut std::net::TcpStream, logo: Option<&[u8]>, title: &str, hint: &str) {
    let body = page(logo, title, hint);
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    // The browser may already have gone away; there is nobody left to tell.
    if let Err(error) = stream
        .write_all(response.as_bytes())
        .and_then(|()| stream.flush())
    {
        tracing::debug!("could not answer the browser: {error}");
    }
}

/// 32 random bytes as base64url without padding, for the PKCE verifier, the state and the
/// elicitation id.
fn random_token() -> Result<String, String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| format!("no randomness available: {error}"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// S256: base64url(sha256(verifier)), unpadded.
fn code_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Escape everything outside the unreserved set, which is stricter than needed and never
/// wrong.
fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(key), percent_decode(value))
        })
        .collect()
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        let escaped = (byte == b'%')
            .then(|| bytes.get(index + 1..index + 3))
            .flatten()
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match (escaped, byte) {
            (Some(decoded), _) => {
                out.push(decoded);
                index += 3;
            }
            (None, b'+') => {
                out.push(b' ');
                index += 1;
            }
            (None, byte) => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use std::net::TcpStream;

    use super::*;
    use crate::LlmEnv;

    const INFO: AgentInfo = AgentInfo {
        name: "test-agent",
        display_name: "Test Agent",
        version: "0.0.0",
        env: LlmEnv {
            prefix: "TEST_AGENT",
            dir_name: "test-agent",
            default_model: "onde-kkk",
        },
    };

    fn flow() -> Flow {
        build_flow(
            "https://web.example",
            "http://127.0.0.1:1/v1/cli/token",
            INFO.name,
            TcpListener::bind(("127.0.0.1", 0)).expect("bind"),
        )
        .expect("flow")
    }

    fn port(flow: &Flow) -> u16 {
        flow.listener.local_addr().unwrap().port()
    }

    fn query_value(url: &str, name: &str) -> String {
        let query = url.split_once('?').expect("query").1;
        parse_query(query)
            .into_iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
            .expect(name)
    }

    fn grant(models: &[&str]) -> Grant {
        Grant {
            key: "app-1:secret".into(),
            email: Some("someone@example.test".into()),
            org: None,
            app: Some(Named {
                id: "a".into(),
                name: "Laptop".into(),
            }),
            cloud_models: models.iter().map(|model| model.to_string()).collect(),
        }
    }

    /// Plays the browser: one request to the loopback listener, returns the page.
    fn visit(port: u16, target: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        write!(stream, "GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").expect("write");
        let mut page = String::new();
        stream.read_to_string(&mut page).ok();
        page
    }

    #[test]
    fn the_method_is_an_agent_method_named_onde() {
        let method = OndeSignIn::new(INFO).method();
        assert!(matches!(method, AuthMethod::Agent(_)));
        assert_eq!(&*method.id().0, ONDE_SIGN_IN_METHOD_ID);
        assert_eq!(method.name(), "Sign in with Onde");
    }

    #[test]
    fn terminal_hint_defaults_to_setup_and_can_be_replaced() {
        let default = OndeSignIn::new(INFO).error("it broke");
        assert!(
            format!("{default:?}").contains("It broke. Try again, or run `test-agent --setup`")
        );
        let custom = OndeSignIn::new(INFO)
            .terminal_hint("t agent --login")
            .error("x");
        assert!(format!("{custom:?}").contains("`t agent --login`"));
    }

    #[test]
    fn code_challenge_matches_rfc_7636_example() {
        assert_eq!(
            code_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn the_authorize_url_names_this_agent_and_a_loopback_callback() {
        let flow = flow();
        let url = flow.authorize_url();

        assert!(url.starts_with("https://web.example/connect?"), "{url}");
        let redirect = query_value(url, "redirect_uri");
        assert_eq!(
            redirect,
            format!("http://127.0.0.1:{}/callback", port(&flow))
        );
        assert_eq!(query_value(url, "client"), "test-agent");
        assert_eq!(query_value(url, "state"), flow.state);
        let challenge = query_value(url, "code_challenge");
        assert_eq!(challenge.len(), 43);
        assert_eq!(challenge, code_challenge(&flow.verifier));
        assert_ne!(flow.verifier, flow.state);
        assert!(!url.contains(&flow.verifier), "the verifier stays here");
    }

    #[test]
    fn page_carries_the_title_hint_and_an_optional_logo() {
        let with = page(Some(b"png"), "Connected", "You can close this tab.");
        assert!(with.contains("<h1>Connected</h1>"));
        assert!(with.contains("<p>You can close this tab.</p>"));
        assert!(with.contains("data:image/png;base64,"));
        let without = page(None, "Nothing to do here", "");
        assert!(!without.contains("<p>") && !without.contains("<img"));
        assert_eq!(escape_html("<A&B>"), "&lt;A&amp;B&gt;");
    }

    #[test]
    fn a_stray_request_is_ignored_and_the_callback_returns_the_code() {
        let flow = flow();
        let port = port(&flow);
        let state = flow.state.clone();
        let browser = std::thread::spawn(move || {
            assert!(visit(port, "/favicon.ico").contains("Nothing to do here"));
            // Pending: the stream is returned unanswered, so don't read it here.
            let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(
                stream,
                "GET /callback?code=abc%2Bd&state={state} HTTP/1.1\r\n\r\n"
            )
            .unwrap();
            stream
        });

        let (code, _) =
            wait_for_code(flow.listener, &flow.state, Duration::from_secs(5), None).expect("code");

        assert_eq!(code, "abc+d");
        drop(browser.join());
    }

    #[test]
    fn a_callback_for_another_request_is_refused() {
        let flow = flow();
        let port = port(&flow);
        let browser = std::thread::spawn(move || visit(port, "/callback?code=abc&state=forged"));

        let refused = wait_for_code(flow.listener, &flow.state, Duration::from_secs(5), None);

        assert_eq!(
            refused.err().unwrap(),
            "the sign-in response did not match this request"
        );
        assert!(browser.join().unwrap().contains("didn't match"));
    }

    #[test]
    fn a_declined_sign_in_says_so() {
        let flow = flow();
        let port = port(&flow);
        let target = format!("/callback?error=access_denied&state={}", flow.state);
        let browser = std::thread::spawn(move || visit(port, &target));

        let declined = wait_for_code(flow.listener, &flow.state, Duration::from_secs(5), None);

        assert_eq!(
            declined.err().unwrap(),
            "sign-in was declined (access_denied)"
        );
        assert!(browser.join().unwrap().contains("Sign-in cancelled"));
    }

    #[test]
    fn nobody_coming_back_times_out() {
        let flow = flow();
        let waited = wait_for_code(flow.listener, &flow.state, Duration::from_millis(200), None);
        assert_eq!(waited.err().unwrap(), "timed out waiting for the browser");
    }

    /// A one-shot HTTP server answering the token request with `status` and `body`; returns
    /// its URL and the request body it saw.
    async fn token_server(
        status: u16,
        body: serde_json::Value,
    ) -> (String, tokio::sync::oneshot::Receiver<serde_json::Value>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1/cli/token", listener.local_addr().unwrap());
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let request_body = loop {
                let n = socket.read(&mut chunk).await.unwrap();
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                if let Some(end) = text.find("\r\n\r\n") {
                    let len = text[..end]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if buf.len() >= end + 4 + len {
                        break buf[end + 4..end + 4 + len].to_vec();
                    }
                }
            };
            let _ = tx.send(serde_json::from_slice(&request_body).unwrap());
            let payload = body.to_string();
            let response = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        (url, rx)
    }

    fn flow_to(token_url: &str) -> Flow {
        build_flow(
            "https://web.example",
            token_url,
            INFO.name,
            TcpListener::bind(("127.0.0.1", 0)).unwrap(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn a_connect_swaps_the_code_stores_the_grant_and_answers_the_tab() {
        let (token_url, request) = token_server(
            200,
            serde_json::json!({
                "key": "app-1:secret", "user_token": "tok", "email": "a@b.c",
                "org": {"id": "o", "name": "Org"}, "app": {"id": "a", "name": "App"},
                "cloud_models": ["onde-air"],
            }),
        )
        .await;
        let flow = flow_to(&token_url);
        let (port, state, verifier) = (port(&flow), flow.state.clone(), flow.verifier.clone());
        let redirect_uri = flow.redirect_uri.clone();
        let browser = tokio::task::spawn_blocking(move || {
            visit(port, &format!("/callback?code=one-time&state={state}"))
        });
        let mut stored = None;
        let grant =
            complete_loopback_within(flow, Duration::from_secs(5), "Test <Agent>", None, |g| {
                stored = Some(g.key.clone());
                Ok(())
            })
            .await
            .unwrap();

        assert_eq!(grant.key, "app-1:secret");
        assert_eq!(grant.cloud_models, ["onde-air"]);
        assert_eq!(stored.as_deref(), Some("app-1:secret"));
        assert!(
            browser
                .await
                .unwrap()
                .contains("Connected to Test &lt;Agent&gt;")
        );
        let sent = request.await.unwrap();
        assert_eq!(sent["code"], "one-time");
        assert_eq!(sent["code_verifier"], verifier);
        assert_eq!(sent["redirect_uri"], redirect_uri);
    }

    #[tokio::test]
    async fn a_rejected_code_surfaces_the_server_reason_and_the_tab_says_so() {
        let (token_url, _request) = token_server(
            400,
            serde_json::json!({"error": "invalid_grant", "error_description": "code expired"}),
        )
        .await;
        let flow = flow_to(&token_url);
        let (port, state) = (port(&flow), flow.state.clone());
        let browser = tokio::task::spawn_blocking(move || {
            visit(port, &format!("/callback?code=old&state={state}"))
        });

        let err = complete_loopback_within(flow, Duration::from_secs(5), "Test", None, |_| Ok(()))
            .await
            .unwrap_err();

        assert_eq!(err, "sign-in failed: code expired");
        assert!(browser.await.unwrap().contains("Sign-in did not complete"));
    }

    #[test]
    fn the_stored_model_is_one_the_app_may_use() {
        assert_eq!(pick_model(&grant(&[]), "onde-kkk"), "onde-kkk");
        assert_eq!(
            pick_model(&grant(&["onde-fast", "onde-kkk"]), "onde-kkk"),
            "onde-kkk"
        );
        assert_eq!(pick_model(&grant(&["onde-fast"]), "onde-kkk"), "onde-fast");
    }

    #[test]
    fn a_sign_in_is_stored_privately_and_forgotten_without_touching_other_lines() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("env"),
            "TEST_AGENT_YOLO=1\nONDE_API_KEY = old:key\n",
        )
        .unwrap();

        save_grant_in(dir.path(), &INFO, &grant(&["onde-fast"])).unwrap();

        let env = std::fs::read_to_string(dir.path().join("env")).unwrap();
        assert!(env.contains("TEST_AGENT_YOLO=1\n"));
        assert!(env.contains("ONDE_API_KEY=app-1:secret\n"));
        assert!(!env.contains("old:key"), "{env}");
        assert!(env.contains("TEST_AGENT_PROVIDER=onde\n"));
        assert!(env.contains("TEST_AGENT_MODEL=onde-fast\n"));
        let session = std::fs::read_to_string(dir.path().join("session.json")).unwrap();
        assert!(session.contains("Laptop") && !session.contains("secret"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for file in ["env", "session.json"] {
                let mode = std::fs::metadata(dir.path().join(file))
                    .unwrap()
                    .permissions()
                    .mode();
                assert_eq!(mode & 0o777, 0o600, "{file}");
            }
        }

        forget_in(&[dir.path().join("env")], &session_vars(&INFO)).unwrap();

        assert_eq!(
            std::fs::read_to_string(dir.path().join("env")).unwrap(),
            "TEST_AGENT_YOLO=1\n"
        );
    }

    #[test]
    fn forgetting_the_only_lines_removes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        save_grant_in(dir.path(), &INFO, &grant(&[])).unwrap();

        forget_in(&[dir.path().join("env")], &session_vars(&INFO)).unwrap();

        assert!(!dir.path().join("env").exists());
    }

    #[test]
    fn forgetting_covers_every_file_and_hand_written_lines() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(
            &a,
            "ONDE_API_KEY = spaced:key\n\
             export  TEST_AGENT_MODEL\t=onde-fast\n  \
             export TEST_AGENT_PROVIDER= onde\n\
             ONDE_API_KEY_OLD=kept\n\
             # ONDE_API_KEY=commented\n",
        )
        .unwrap();
        std::fs::write(&b, "OPENAI_API_KEY=sk-x\nTEST_AGENT_YOLO=1\n").unwrap();

        forget_in(
            &[a.clone(), b.clone(), dir.path().join("missing")],
            &session_vars(&INFO),
        )
        .unwrap();

        assert_eq!(
            std::fs::read_to_string(a).unwrap(),
            "ONDE_API_KEY_OLD=kept\n# ONDE_API_KEY=commented\n"
        );
        assert_eq!(std::fs::read_to_string(b).unwrap(), "TEST_AGENT_YOLO=1\n");
    }

    #[test]
    fn query_values_round_trip() {
        let value = "http://127.0.0.1:1/callback?a=b c&d";
        let decoded = parse_query(&format!("x={}", percent_encode(value)));
        assert_eq!(decoded, vec![("x".to_string(), value.to_string())]);
        assert_eq!(percent_decode("%zz%4"), "%zz%4");
    }
}
