//! The scriptable MCP server the conformance suite connects to. Test builds only.

#[tokio::main]
async fn main() {
    ed_mcp::test_server::run().await;
}
