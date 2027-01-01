# ed-acp

An [Agent Client Protocol](https://agentclientprotocol.com) v1 server for Onde agents.

It is the part of an ACP agent that is the same for every product: `initialize` and version
negotiation, auth, durable sessions, the model picker, prompt content, the turn loop against Onde
Cloud (or any OpenAI API compatible endpoint) with streaming, tool approval, workspace tools routed through the client, and MCP servers
(stdio and streamable HTTP) through [`ed-mcp`](https://crates.io/crates/ed-mcp). A product
supplies a `Profile`: its name, prompt, tools, slash commands and built-in MCP servers.

Test an agent built on it with [`ed-acp-testkit`](https://crates.io/crates/ed-acp-testkit), and
drive it from a terminal with [`ed-acp-tui`](https://crates.io/crates/ed-acp-tui).

## The model an app has assigned

With the `local` feature, a host can run the model that Onde Models assigns to its app in place
of one of onde's, so the model changes without a release:

```rust
ed_acp::set_assigned_model(Some(ed_acp::AssignedModel {
    environment: ed_acp::Environment::Production,
    app_id: "<your Onde app id>".to_string(),
    app_secret: String::new(), // empty is enough for a public model
    in_place_of: MODEL_ID.to_string(),
}));
ed_acp::load(MODEL_ID).await?;
```

`MODEL_ID` stays the name turns ask for. It is also what loads when nothing is assigned, or when
the assigned model cannot be fetched, checked or loaded. `ed_acp::loaded_model_name()` says
which one is running.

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
