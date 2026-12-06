//! Integration test: an editor without terminal auth signs in through the browser, with the test
//! playing both the editor and the browser against a stub of Onde. Put it in `tests/` and set the
//! two constants. For a `<cli> agent --acp` agent, point `AGENT` at the test wrapper binary.
//!
//! Needs dev-dependencies `ed-acp-testkit`, `reqwest`, `serde_json` and `tokio` (full).

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use ed_acp_testkit::{Env, Raw, temp_dir};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

/// The agent binary, which the testkit starts with `--acp`.
const AGENT: &str = env!("CARGO_BIN_EXE_eda");
/// The agent's `LlmEnv` prefix.
const PREFIX: &str = "EDA";

const KEY: &str = "app-1:signed-in-secret";

/// `Authorization` by path.
type Seen = Arc<Mutex<HashMap<String, String>>>;

#[tokio::test]
async fn an_editor_without_terminal_auth_signs_in_through_the_browser() {
    let home = temp_dir("sign-in-home");
    let work = temp_dir("sign-in-work");
    let (onde, seen) = onde_stub().await;
    let mut environment = Env {
        bin: AGENT.into(),
        prefix: PREFIX,
        vars: Vec::new(),
    };
    let home_text = home.display().to_string();
    environment.set("HOME", home_text.clone());
    environment.set("PATH", home_text.clone());
    environment.set(&format!("{PREFIX}_DATA_DIR"), home_text);
    environment.set(&format!("{PREFIX}_BASE_URL"), onde);
    environment.set("ONDE_WEB_URL", "https://connect.example.test");
    let mut agent = Raw::spawn(&environment);

    // What Android Studio sends: no terminal, no terminal auth, URL elicitation.
    let hello = agent
        .ok(
            "initialize",
            json!({ "protocolVersion": 1, "clientCapabilities": {
                "fs": { "readTextFile": true, "writeTextFile": true }, "terminal": false,
                "auth": {}, "elicitation": { "form": {}, "url": {} } } }),
        )
        .await;
    assert_eq!(hello["authMethods"][0]["id"], "onde", "{hello}");
    let new_session = json!({ "cwd": work, "mcpServers": [] });
    let refused = agent
        .call("session/new", new_session.clone())
        .await
        .expect_err("not signed in yet");
    assert_eq!(refused["code"], -32000);

    let signed_in = sign_in_as_the_editor(&mut agent).await;

    assert!(signed_in.get("error").is_none(), "{signed_in}");
    let stored = std::fs::read_to_string(home.join("env")).expect("stored sign-in");
    assert!(stored.contains(&format!("ONDE_API_KEY={KEY}")), "{stored}");
    let session = agent.new_session(&work, json!([])).await;
    assert_eq!(
        agent.text_prompt(&session, "hi").await["stopReason"],
        "end_turn"
    );
    let sent = seen.lock().expect("seen").clone();
    assert_eq!(
        sent.get("/v1/chat/completions").map(String::as_str),
        Some(format!("Bearer {KEY}").as_str()),
        "{sent:?}"
    );

    agent.ok("logout", json!({})).await;
    assert!(!home.join("env").exists());
    let refused = agent
        .call("session/new", new_session)
        .await
        .expect_err("signed out");
    assert_eq!(refused["code"], -32000);
    agent.finish().await;
}

/// The editor's side of `authenticate`: accept the URL elicitation, then play the browser, which
/// onde-web would send back to the agent's loopback callback with a one-time code.
async fn sign_in_as_the_editor(agent: &mut Raw) -> Value {
    let id = agent.next_id;
    agent.next_id += 1;
    agent
        .send(
            json!({ "jsonrpc": "2.0", "id": id, "method": "authenticate",
                      "params": { "methodId": "onde" } }),
        )
        .await;
    loop {
        let message = agent.next_message().await;
        if message["method"] == "elicitation/create" {
            let url = message["params"]["url"]
                .as_str()
                .expect("a sign-in URL")
                .to_string();
            assert!(url.contains("/connect?redirect_uri="), "{url}");
            agent
                .send(json!({ "jsonrpc": "2.0", "id": message["id"],
                              "result": { "action": "accept" } }))
                .await;
            let query = |name: &str| {
                url.split(['?', '&'])
                    .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
                    .map(|value| value.replace("%3A", ":").replace("%2F", "/"))
                    .expect("query value")
            };
            let callback = format!(
                "{}?code=one-time&state={}",
                query("redirect_uri"),
                query("state")
            );
            tokio::spawn(async move {
                let page = reqwest::get(callback).await.expect("callback").text().await;
                assert!(page.expect("page").contains("Connected"));
            });
        } else if message.get("method").is_none() && message["id"] == json!(id) {
            return message;
        } else {
            agent.notes.push(message);
        }
    }
}

/// onde-cloud's code exchange, model list and completions on one port.
async fn onde_stub() -> (String, Seen) {
    let seen = Seen::default();
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    let recorded = Arc::clone(&seen);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let seen = Arc::clone(&recorded);
            tokio::spawn(async move {
                let request = read_request(&mut socket).await;
                let path = request.split_whitespace().nth(1).unwrap_or_default();
                let authorization = request
                    .lines()
                    .find_map(|line| line.strip_prefix("authorization: "))
                    .unwrap_or_default();
                seen.lock()
                    .expect("seen")
                    .insert(path.to_string(), authorization.to_string());
                let (kind, body) = if path.ends_with("/cli/token") {
                    let grant = json!({ "key": KEY, "user_token": "unused",
                        "email": "someone@example.test", "app": { "id": "a", "name": "Laptop" },
                        "cloud_models": ["onde-balanced"] });
                    ("application/json", grant.to_string())
                } else if path.ends_with("/models") {
                    let models = json!({ "object": "list",
                        "data": [{ "id": "onde-balanced", "object": "model" }] });
                    ("application/json", models.to_string())
                } else {
                    let chunk = json!({ "choices": [{ "index": 0, "finish_reason": "stop",
                        "delta": { "content": "hello" } }] });
                    (
                        "text/event-stream",
                        format!("data: {chunk}\n\ndata: [DONE]\n\n"),
                    )
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\n\
                     connection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.expect("answer");
            });
        }
    });
    (format!("http://{address}/v1"), seen)
}

/// The head of a request, once its whole body has arrived.
async fn read_request(socket: &mut TcpStream) -> String {
    let mut bytes = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        let read = socket.read(&mut buffer).await.expect("read");
        bytes.extend_from_slice(buffer.get(..read).unwrap_or_default());
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .and_then(|length| length.parse::<usize>().ok())
                .unwrap_or(0);
            if body.len() >= length || read == 0 {
                return head.to_string();
            }
        }
        if read == 0 {
            return text;
        }
    }
}
