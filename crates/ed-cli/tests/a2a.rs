//! `eda --a2a` through the real binary and a scripted model, including one agent calling
//! another. The protocol itself (error codes, streaming, cancel) is tested in `ed-a2a`; these
//! check what `eda` wires up on top: the card, tool approval and the peer tools.

use std::process::Stdio;
use std::time::Duration;

use ed_acp_testkit::{Step, Target, mock, temp_dir};
use serde_json::{Value, json};
use tokio::process::{Child, Command};

fn target() -> Target {
    Target {
        bin: env!("CARGO_BIN_EXE_eda").into(),
        name: "eda",
        env_prefix: "EDA",
        mcp_stub: env!("CARGO_BIN_EXE_eda-mcp-stub").into(),
        base_tool_count: 7,
        env: vec![(
            "HOME".to_string(),
            temp_dir("eda-home").display().to_string(),
        )],
    }
}

struct Server {
    base: String,
    http: reqwest::Client,
    _child: Child,
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Start `eda --a2a` on a free port with `extra` environment and wait for its card.
async fn serve(url: &str, work: &std::path::Path, extra: &[(&str, String)], yolo: bool) -> Server {
    let port = free_port();
    let env = target().env(&temp_dir("eda-data"), url);
    let mut cmd = Command::new(&env.bin);
    cmd.args(["--a2a", "--port", &port.to_string()])
        .env_clear()
        .current_dir(work)
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    if yolo {
        cmd.arg("--yolo");
    }
    for (k, v) in &env.vars {
        cmd.env(k, v);
    }
    for (k, v) in extra {
        cmd.env(k, v);
    }
    let child = cmd.spawn().expect("spawn eda --a2a");
    let base = format!("http://127.0.0.1:{port}");
    let http = reqwest::Client::new();
    for _ in 0..100 {
        if http
            .get(format!("{base}/.well-known/agent-card.json"))
            .send()
            .await
            .is_ok()
        {
            return Server {
                base,
                http,
                _child: child,
            };
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("eda --a2a did not start");
}

impl Server {
    async fn rpc(&self, method: &str, params: Value) -> Value {
        self.http
            .post(format!("{}/", self.base))
            .header("A2A-Version", "1.0")
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn say(&self, text: &str, context: Option<&str>, task: Option<&str>) -> Value {
        // Unset fields are left out: the A2A server rejects an explicit null.
        let mut message = json!({
            "messageId": uuid(), "role": "ROLE_USER", "parts": [{"text": text}],
        });
        if let Some(context) = context {
            message["contextId"] = json!(context);
        }
        if let Some(task) = task {
            message["taskId"] = json!(task);
        }
        self.rpc("SendMessage", json!({"message": message})).await
    }
}

fn uuid() -> String {
    format!("m-{}", free_port())
}

fn reply_text(task: &Value) -> String {
    task["artifacts"][0]["parts"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

#[tokio::test]
async fn card_and_a_completed_task() {
    let (url, _) = mock(vec![Step::Final("hello from a2a")]).await;
    let s = serve(&url, &temp_dir("eda-work"), &[], false).await;

    let card: Value = s
        .http
        .get(format!("{}/.well-known/agent-card.json", s.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    for field in [
        "name",
        "description",
        "supportedInterfaces",
        "version",
        "capabilities",
        "defaultInputModes",
        "defaultOutputModes",
        "skills",
    ] {
        assert!(!card[field].is_null(), "card lacks {field}: {card}");
    }
    assert_eq!(card["supportedInterfaces"][0]["protocolBinding"], "JSONRPC");
    assert_eq!(card["capabilities"]["streaming"], true);

    let r = s.say("hi", None, None).await;
    let task = &r["result"]["task"];
    assert_eq!(task["status"]["state"], "TASK_STATE_COMPLETED", "{r}");
    assert_eq!(reply_text(task), "hello from a2a");
}

#[tokio::test]
async fn a_mutating_tool_waits_for_the_caller() {
    let work = temp_dir("eda-work");
    let (url, _) = mock(vec![
        Step::ToolCall {
            name: "write_file",
            arguments: json!({"path": "out.txt", "content": "hi"}),
        },
        Step::Final("written"),
    ])
    .await;
    let s = serve(&url, &work, &[], false).await;

    let r = s.say("write it", None, None).await;
    let task = &r["result"]["task"];
    assert_eq!(task["status"]["state"], "TASK_STATE_INPUT_REQUIRED", "{r}");
    assert!(!work.join("out.txt").exists(), "ran before approval");
    assert!(task["status"]["message"]["parts"][1]["data"]["permission"]["options"].is_array());
    let (id, ctx) = (
        task["id"].as_str().unwrap(),
        task["contextId"].as_str().unwrap(),
    );

    let garbled = s.say("maybe?", Some(ctx), Some(id)).await;
    assert_eq!(
        garbled["result"]["task"]["status"]["state"], "TASK_STATE_INPUT_REQUIRED",
        "{garbled}"
    );
    assert!(
        !work.join("out.txt").exists(),
        "ran on an unreadable answer"
    );

    let done = s.say("allow", Some(ctx), Some(id)).await;
    assert_eq!(
        done["result"]["task"]["status"]["state"], "TASK_STATE_COMPLETED",
        "{done}"
    );
    assert_eq!(std::fs::read_to_string(work.join("out.txt")).unwrap(), "hi");
}

#[tokio::test]
async fn one_agent_messages_another() {
    // B answers with a fact; A calls B through a2a_send_message, then repeats what it heard.
    let (b_url, _) = mock(vec![Step::Final("the answer is 42")]).await;
    let b = serve(&b_url, &temp_dir("eda-work"), &[], false).await;

    let (a_url, a_stats) = mock(vec![
        Step::ToolCall {
            name: "a2a_send_message",
            arguments: json!({"agent": "bee", "text": "what is the answer?"}),
        },
        Step::Final("relayed"),
    ])
    .await;
    let peers = format!("bee={}/.well-known/agent-card.json", b.base);
    let a = serve(
        &a_url,
        &temp_dir("eda-work"),
        &[("EDA_A2A_PEERS", peers)],
        true,
    )
    .await;

    let r = a.say("ask bee", None, None).await;
    assert_eq!(
        r["result"]["task"]["status"]["state"], "TASK_STATE_COMPLETED",
        "{r}"
    );

    let payloads = a_stats.payloads.lock().unwrap();
    let names: Vec<&str> = payloads[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect();
    assert!(
        names.contains(&"a2a_send_message") && names.contains(&"a2a_list_agents"),
        "{names:?}"
    );
    let tool_result = payloads[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "tool")
        .unwrap();
    let content = tool_result["content"].as_str().unwrap();
    assert!(content.contains("the answer is 42"), "{content}");
    assert!(
        content.contains("TASK_STATE_COMPLETED") || content.contains("Completed"),
        "{content}"
    );
}
