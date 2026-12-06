# ed-acp

An [Agent Client Protocol](https://agentclientprotocol.com) v1 server for Onde agents.

It is the part of an ACP agent that is the same for every product: `initialize` and version
negotiation, auth, durable sessions, the model picker, prompt content, the turn loop against Onde
Cloud (or any OpenAI API compatible endpoint) with streaming, tool approval, workspace tools routed through the client, and MCP servers
(stdio and streamable HTTP) through [`ed-mcp`](https://crates.io/crates/ed-mcp). A product
supplies a `Profile`: its name, prompt, tools, slash commands and built-in MCP servers.

Test an agent built on it with [`ed-acp-testkit`](https://crates.io/crates/ed-acp-testkit), and
drive it from a terminal with [`ed-acp-tui`](https://crates.io/crates/ed-acp-tui).

## Sign in with Onde

Without a `Profile::auth`, the only sign-in is terminal auth (`--setup`, paste a key), which
Android Studio doesn't offer. Return `OndeSignIn` and the agent offers a browser sign-in to
Onde Inference instead, through URL elicitation when the client supports it:

```rust
fn auth(&self) -> Option<Arc<dyn AuthProvider>> {
    Some(Arc::new(OndeSignIn::new(self.info())))
}
```

The key lands in the same `env` file `--setup` writes. `OndeSignIn::login_in_terminal` backs a
`--login` flag, and `logo_png` and `terminal_hint` adjust the page and the error text.

## Copyright

© 2026 Seto Elkahfi ([Onde Inference](https://ondeinference.com)).
Licensed under MIT or Apache-2.0.
