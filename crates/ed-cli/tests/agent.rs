//! What `eda` adds on top of `ed-acp`, checked through the real binary.

use ed_acp_testkit::{Raw, Step, Target, mock, temp_dir};
use serde_json::json;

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

#[tokio::test]
async fn search_runs_without_asking_and_instructions_reach_the_model() {
    let work = temp_dir("eda-work");
    std::fs::write(work.join("AGENTS.md"), "Always say hello.").unwrap();
    std::fs::write(work.join("code.rs"), "fn needle() {}\n").unwrap();
    let (url, stats) = mock(vec![
        Step::ToolCall {
            name: "search_text",
            arguments: json!({"pattern": "needle", "glob": "*.rs"}),
        },
        Step::Final("done"),
    ])
    .await;
    let mut agent = Raw::spawn(&target().env(&temp_dir("eda-data"), &url));
    agent.initialize().await;
    let session = agent.new_session(&work, json!([])).await;
    agent.text_prompt(&session, "find needle").await;

    assert!(agent.permissions.is_empty(), "{:?}", agent.permissions);
    {
        let payloads = stats.payloads.lock().unwrap();
        let system = payloads[0]["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("Always say hello."), "{system}");
        let result = payloads[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["role"] == "tool")
            .unwrap();
        assert!(
            result["content"]
                .as_str()
                .unwrap()
                .contains("code.rs:1: fn needle() {}"),
            "{result}"
        );
    }
    agent.finish().await;
}
