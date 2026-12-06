//! The ACP v1 conformance suite against the real `eda` binary and a scripted model.

fn target() -> ed_acp_testkit::Target {
    ed_acp_testkit::Target {
        bin: env!("CARGO_BIN_EXE_eda").into(),
        name: "eda",
        env_prefix: "EDA",
        mcp_stub: env!("CARGO_BIN_EXE_eda-mcp-stub").into(),
        // Five workspace tools and two search tools.
        base_tool_count: 7,
        env: vec![
            // Keep the suite away from the developer's own settings and key.
            (
                "HOME".to_string(),
                ed_acp_testkit::temp_dir("eda-home").display().to_string(),
            ),
            // A named provider means a key of the caller's own, so the terminal `--setup`
            // sign-in the suite checks stays on offer. The browser sign-in has its own test.
            ("EDA_PROVIDER".to_string(), "onde".to_string()),
        ],
    }
}

ed_acp_testkit::conformance_suite!(target);
