//! The ACP v1 conformance suite against the real `eda` binary and a scripted model.

fn target() -> ed_acp_testkit::Target {
    ed_acp_testkit::Target {
        bin: env!("CARGO_BIN_EXE_eda").into(),
        name: "eda",
        env_prefix: "EDA",
        mcp_stub: env!("CARGO_BIN_EXE_eda-mcp-stub").into(),
        // Five workspace tools and two search tools.
        base_tool_count: 7,
        // Keep the suite away from the developer's own settings and key.
        env: vec![(
            "HOME".to_string(),
            ed_acp_testkit::temp_dir("eda-home").display().to_string(),
        )],
    }
}

ed_acp_testkit::conformance_suite!(target);
