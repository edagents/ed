//! [`Provider::Local`](crate::llm::Provider::Local): the turn loop on an on-device model, with
//! onde.
//!
//! The rest of `ed-acp` keeps the conversation as OpenAI chat-completions JSON and calls
//! [`LlmClient::complete`](crate::llm::LlmClient::complete) once per model turn with all of it.
//! This module converts that JSON to onde's [`ChatTurn`]s and runs
//! [`ChatEngine::complete_streaming`], which takes the whole conversation each call and leaves the
//! engine's own history alone. One engine serves the process; it loads the requested model on
//! first use (downloading it the first time) and swaps it when the session picks another.
//!
//! A turn's reasoning and text are reported through `on_delta` as the model writes them. A
//! turn that only thinks past [`MAX_REASONING_TOKENS`] is run again with thinking off, so it
//! still ends in a reply or a tool call.
//!
//! Without the `local` feature the provider is still selectable but every turn fails with an
//! error that says how to enable it.

#[cfg(feature = "local")]
#[allow(deprecated)]
pub use enabled::{
    AssignedModel, catalog, complete, load, loaded_model, loaded_model_name, set_app_id,
    set_assigned_model, set_sampling, unload,
};

#[cfg(not(feature = "local"))]
pub use disabled::{catalog, complete};

#[cfg(not(feature = "local"))]
mod disabled {
    use serde_json::Value;

    use crate::llm::{Completion, Delta, ModelInfo};

    pub fn catalog() -> Vec<ModelInfo> {
        Vec::new()
    }

    pub async fn complete(
        _model: &str,
        _messages: &[Value],
        _tools: &Value,
        _on_delta: impl FnMut(Delta<'_>),
    ) -> anyhow::Result<Completion> {
        anyhow::bail!(
            "this agent was built without on-device inference; rebuild it with ed-acp's `local` \
             feature, or choose another provider"
        )
    }
}

#[cfg(feature = "local")]
mod enabled {
    use std::sync::{Mutex as StdMutex, OnceLock};

    use anyhow::{Context, Result, anyhow, bail};
    use onde::inference::models::{SUPPORTED_MODEL_INFO, TOOL_CALLING_MODELS};
    use onde::inference::{
        ChatEngine, ChatTurn, CompletionDelta, GgufModelConfig, SamplingConfig, StreamOptions,
        ToolCallRequest as OndeCall, ToolCallingSupport, ToolDefinition,
    };
    use serde_json::Value;
    use smbcloud_gresiq_sdk::Environment;
    use tokio::sync::Mutex;

    use crate::llm::{Completion, Delta, ModelInfo, ToolCallRequest, Usage};

    /// The process's engine and the model loaded in it. The mutex is held across a turn, so
    /// sessions take turns on the one model instead of swapping it under each other.
    struct Local {
        engine: ChatEngine,
        loaded: Mutex<Option<String>>,
    }

    fn local() -> &'static Local {
        static LOCAL: OnceLock<Local> = OnceLock::new();
        LOCAL.get_or_init(|| Local {
            engine: ChatEngine::new(),
            loaded: Mutex::new(None),
        })
    }

    /// How many tokens a turn may think before it is run again with thinking off. A small
    /// model can think until its token budget is gone and never answer. Phones are slower,
    /// so they stop sooner.
    pub(super) const MAX_REASONING_TOKENS: u64 =
        if cfg!(any(target_os = "ios", target_os = "android")) {
            1024
        } else {
            2048
        };

    /// The options for a turn: capped thinking first, and no thinking once the cap was hit.
    pub(super) fn options(thought_too_long: bool) -> StreamOptions {
        if thought_too_long {
            StreamOptions {
                thinking: Some(false),
                max_reasoning_tokens: None,
            }
        } else {
            StreamOptions {
                thinking: None,
                max_reasoning_tokens: Some(MAX_REASONING_TOKENS),
            }
        }
    }

    /// Does nothing. The engine reports usage through [`onde::pulse`].
    #[deprecated(
        since = "1.10.0",
        note = "the app id no longer does anything; call `ed_acp::pulse::set_key` with a publishable key"
    )]
    pub fn set_app_id(_app_id: Option<String>) {}

    /// The model the engine has loaded, or `None` before the first load and after [`unload`].
    /// Waits for a turn or load in progress, since they hold the same lock.
    pub async fn loaded_model() -> Option<String> {
        local().loaded.lock().await.clone()
    }

    /// Frees the loaded model. The next turn or [`load`] loads one again. Waits for a turn in
    /// progress rather than pulling the model out from under it.
    pub async fn unload() {
        let local = local();
        let mut loaded = local.loaded.lock().await;
        local.engine.unload_model().await;
        *loaded = None;
    }

    /// Loads `model` ahead of the first turn, downloading it the first time, and returns how
    /// long that took (zero if it was already loaded). A host calls this to show progress
    /// or to warm the engine, and so it can time the load on its own.
    pub async fn load(model: &str) -> Result<std::time::Duration> {
        let local = local();
        let mut loaded = local.loaded.lock().await;
        if loaded.as_deref() == Some(model) {
            return Ok(std::time::Duration::ZERO);
        }
        let started = std::time::Instant::now();
        load_locked(local, &mut loaded, model).await?;
        Ok(started.elapsed())
    }

    /// The model Onde Models assigns to an app, served in place of one of onde's.
    #[derive(Clone)]
    pub struct AssignedModel {
        /// The smbCloud to ask.
        pub environment: Environment,
        /// The Onde app whose assignment to use.
        pub app_id: String,
        /// The app's secret, or empty when the assigned model is public.
        pub app_secret: String,
        /// The on-device model id it stands in for, and the one loaded when the
        /// assignment cannot be used.
        pub in_place_of: String,
    }

    static ASSIGNED: StdMutex<Option<AssignedModel>> = StdMutex::new(None);

    /// Runs the model assigned to an app wherever [`AssignedModel::in_place_of`]
    /// is asked for. That model is loaded itself when the app has none assigned,
    /// or when the assigned one cannot be fetched, checked or loaded. `None`
    /// goes back to onde's model. Takes effect at the next load.
    ///
    /// The assigned model has to call tools reliably; Ed cannot check that for a
    /// model it does not know.
    pub fn set_assigned_model(assigned: Option<AssignedModel>) {
        *ASSIGNED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = assigned;
    }

    /// The assignment that stands in for `model`, if the host set one for it.
    pub(super) fn assigned_in_place_of(model: &str) -> Option<AssignedModel> {
        ASSIGNED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .filter(|assigned| assigned.in_place_of == model)
    }

    /// The display name of the model in the engine, which differs from
    /// [`loaded_model`] when an assigned one stands in. Waits like it does.
    pub async fn loaded_model_name() -> Option<String> {
        let local = local();
        let _loaded = local.loaded.lock().await;
        local.engine.info().await.model_name
    }

    /// Loads `model` into the engine. The caller holds the `loaded` lock.
    async fn load_locked(local: &Local, loaded: &mut Option<String>, model: &str) -> Result<()> {
        let config = GgufModelConfig::from_supported_model_id(model)
            .ok_or_else(|| anyhow!("{model} is not an on-device model onde supports"))?;
        if onde::inference::models::tool_calling_support(model) != ToolCallingSupport::Supported {
            bail!("{model} can't call tools reliably, so it can't run an agent");
        }
        tracing::info!("loading on-device model {model}");
        *loaded = None;
        if let Some(assigned) = assigned_in_place_of(model) {
            let outcome = local
                .engine
                .load_assigned_model_or(
                    assigned.environment,
                    &assigned.app_id,
                    &assigned.app_secret,
                    config.clone(),
                    None,
                    sampling(),
                )
                .await;
            match outcome {
                Ok(_) => {
                    *loaded = Some(model.to_string());
                    return Ok(());
                }
                Err(error) => tracing::warn!(
                    "couldn't load the model assigned to this app, loading {model}: {error}"
                ),
            }
        }
        local
            .engine
            .load_gguf_model(config, None, sampling())
            .await
            .with_context(|| format!("loading {model}"))?;
        *loaded = Some(model.to_string());
        Ok(())
    }

    /// onde's error text for the NaN or infinite logits a long generation can hit on some
    /// GPUs. The engine is unusable after it until the model is loaded again.
    pub(super) fn is_nan_logits(message: &str) -> bool {
        message.contains("Invalid sampling probability") || message.contains("NaN/Inf logits")
    }

    /// What the host asked for in [`set_sampling`]. `None` leaves it to onde, which picks a
    /// preset from the model and the platform (512 tokens on desktop, fewer on a phone).
    static SAMPLING: StdMutex<Option<SamplingConfig>> = StdMutex::new(None);

    /// Sets the sampling every on-device turn uses: the token budget, temperature and the
    /// rest. Call it once at startup, before the first turn.
    ///
    /// onde's own presets cap a reply at 512 tokens on desktop and 128 on some phones, which
    /// cuts off a turn that has to carry a tool call. A host that knows its prompts sets a
    /// budget that fits them. `None` goes back to onde's choice. Every turn reads the setting
    /// when it starts, so a change applies from the next turn on.
    pub fn set_sampling(sampling: Option<SamplingConfig>) {
        *SAMPLING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = sampling;
    }

    pub(super) fn sampling() -> Option<SamplingConfig> {
        SAMPLING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// onde's tool-calling models, the ones an agent can drive.
    pub fn catalog() -> Vec<ModelInfo> {
        TOOL_CALLING_MODELS
            .iter()
            .map(|id| ModelInfo {
                id: (*id).to_string(),
                owned_by: SUPPORTED_MODEL_INFO
                    .iter()
                    .find(|info| info.id == *id)
                    .map(|info| format!("{} (on device)", info.name)),
            })
            .collect()
    }

    pub async fn complete(
        model: &str,
        messages: &[Value],
        tools: &Value,
        mut on_delta: impl FnMut(Delta<'_>),
    ) -> Result<Completion> {
        let turns = to_turns(messages)?;
        let tools = to_tools(tools);
        let local = local();
        let mut loaded = local.loaded.lock().await;
        if loaded.as_deref() != Some(model) {
            // Which model is assigned is only known once it has been asked for.
            let name = GgufModelConfig::from_supported_model_id(model)
                .filter(|_| assigned_in_place_of(model).is_none())
                .map(|config| config.display_name)
                .unwrap_or_else(|| "the model".to_string());
            on_delta(Delta::Reasoning(&format!(
                "Loading {name} on this device. The first use downloads it.\n"
            )));
            load_locked(local, &mut loaded, model).await?;
        }
        let mut shown = false;
        let mut result = local
            .engine
            .complete_streaming(turns.clone(), &tools, sampling(), options(false), |piece| {
                shown = true;
                forward(piece, &mut on_delta);
            })
            .await;
        // NaN logits leave the engine unusable. Load the model again, so the user doesn't
        // have to restart the app, and run the turn once more. A turn that already showed
        // something is not run again, because its text would appear twice.
        if let Err(error) = &result
            && is_nan_logits(&format!("{error:#}"))
        {
            tracing::warn!("on-device inference hit NaN logits, reloading: {error:#}");
            local.engine.unload_model().await;
            *loaded = None;
            load_locked(local, &mut loaded, model).await?;
            if !shown {
                result = local
                    .engine
                    .complete_streaming(
                        turns.clone(),
                        &tools,
                        sampling(),
                        options(false),
                        |piece| forward(piece, &mut on_delta),
                    )
                    .await;
            }
        }
        // Only thinking was shown so far, so running the turn again repeats no reply.
        if result
            .as_ref()
            .is_ok_and(|turn| turn.finish_reason == StreamOptions::REASONING_LIMIT)
        {
            tracing::info!("on-device thinking hit its limit, answering without it");
            result = local
                .engine
                .complete_streaming(turns, &tools, sampling(), options(true), |piece| {
                    forward(piece, &mut on_delta);
                })
                .await;
        }
        let result = result.context("on-device inference")?;
        drop(loaded);

        Ok(Completion {
            content: result.text,
            tool_calls: result
                .tool_calls
                .into_iter()
                .map(|call| ToolCallRequest {
                    id: call.id,
                    name: call.function_name,
                    arguments: call.arguments,
                    extra_content: None,
                })
                .collect(),
            finish_reason: Some(result.finish_reason),
            usage: Some(Usage {
                prompt_tokens: result.prompt_tokens as u64,
                completion_tokens: result.completion_tokens as u64,
                total_tokens: (result.prompt_tokens + result.completion_tokens) as u64,
            }),
        })
    }

    fn forward(piece: CompletionDelta<'_>, on_delta: &mut impl FnMut(Delta<'_>)) {
        match piece {
            CompletionDelta::Reasoning(text) => on_delta(Delta::Reasoning(text)),
            CompletionDelta::Text(text) => on_delta(Delta::Text(text)),
        }
    }

    /// OpenAI chat messages, as the turn loop keeps them, to onde turns.
    pub(super) fn to_turns(messages: &[Value]) -> Result<Vec<ChatTurn>> {
        messages
            .iter()
            .map(|message| {
                let role = message.get("role").and_then(Value::as_str).unwrap_or("");
                let content = text_of(message.get("content"));
                Ok(match role {
                    "system" | "developer" => ChatTurn::System(content),
                    "user" => ChatTurn::User(content),
                    "assistant" => ChatTurn::Assistant {
                        content,
                        tool_calls: message
                            .get("tool_calls")
                            .and_then(Value::as_array)
                            .map(|calls| calls.iter().map(to_call).collect())
                            .unwrap_or_default(),
                    },
                    "tool" => ChatTurn::Tool {
                        tool_call_id: message
                            .get("tool_call_id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        content,
                    },
                    other => bail!("unexpected message role {other:?}"),
                })
            })
            .collect()
    }

    fn to_call(call: &Value) -> OndeCall {
        let field = |pointer: &str| {
            call.pointer(pointer)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        OndeCall {
            id: field("/id"),
            function_name: field("/function/name"),
            arguments: field("/function/arguments"),
        }
    }

    /// A message's text: a string, or the text parts of a content array. On-device models here
    /// are text-only, so other parts become a short placeholder.
    fn text_of(content: Option<&Value>) -> String {
        match content {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Array(parts)) => parts
                .iter()
                .map(|part| match part.get("type").and_then(Value::as_str) {
                    Some("text") => part
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    Some(kind) => format!("[{kind} omitted: the on-device model reads text only]"),
                    None => String::new(),
                })
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        }
    }

    /// OpenAI `tools` entries to onde tool definitions.
    pub(super) fn to_tools(tools: &Value) -> Vec<ToolDefinition> {
        tools
            .as_array()
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|tool| {
                        let function = tool.get("function")?;
                        Some(ToolDefinition {
                            name: function.get("name")?.as_str()?.to_string(),
                            description: function
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            parameters_schema: function
                                .get("parameters")
                                .cloned()
                                .unwrap_or_else(|| serde_json::json!({"type": "object"}))
                                .to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(all(test, feature = "local"))]
mod tests {
    use onde::inference::{ChatTurn, ToolCallRequest};
    use serde_json::json;

    use super::enabled::{
        AssignedModel, MAX_REASONING_TOKENS, assigned_in_place_of, catalog, is_nan_logits, options,
        sampling, set_assigned_model, set_sampling, to_tools, to_turns,
    };
    use crate::llm::LOCAL_DEFAULT_MODEL;

    #[test]
    fn an_assigned_model_stands_in_for_one_model_only() {
        // Process-wide, like the sampling: no other test reads it.
        set_assigned_model(Some(AssignedModel {
            environment: crate::Environment::Production,
            app_id: "app".to_string(),
            app_secret: String::new(),
            in_place_of: "the-built-in".to_string(),
        }));
        assert_eq!(
            assigned_in_place_of("the-built-in").map(|assigned| assigned.app_id),
            Some("app".to_string())
        );
        assert!(assigned_in_place_of("another").is_none());
        set_assigned_model(None);
        assert!(assigned_in_place_of("the-built-in").is_none());
    }

    #[test]
    fn a_host_can_set_and_clear_the_sampling() {
        use onde::inference::SamplingConfig;

        // The setting is process-wide and the other tests never read it, so this one owns it
        // and puts it back.
        assert!(sampling().is_none());
        set_sampling(Some(SamplingConfig {
            max_tokens: Some(2048),
            ..SamplingConfig::coding()
        }));
        let set = sampling().expect("set");
        assert_eq!(set.max_tokens, Some(2048));
        assert_eq!(set.temperature, SamplingConfig::coding().temperature);
        set_sampling(None);
        assert!(sampling().is_none());
    }

    #[test]
    fn thinking_is_capped_first_and_off_after_the_cap() {
        let first = options(false);
        assert_eq!(first.thinking, None);
        assert_eq!(first.max_reasoning_tokens, Some(MAX_REASONING_TOKENS));

        let again = options(true);
        assert_eq!(again.thinking, Some(false));
        assert_eq!(again.max_reasoning_tokens, None);
    }

    #[test]
    fn nan_logits_errors_are_recognised() {
        assert!(is_nan_logits("Invalid sampling probability: NaN"));
        assert!(is_nan_logits("generation failed: NaN/Inf logits"));
        assert!(!is_nan_logits("out of memory"));
    }

    #[test]
    fn the_default_model_is_in_the_catalog() {
        assert!(catalog().iter().any(|m| m.id == LOCAL_DEFAULT_MODEL));
        assert!(catalog().iter().all(|m| {
            m.owned_by
                .as_deref()
                .is_some_and(|o| o.ends_with("(on device)"))
        }));
    }

    #[test]
    fn messages_become_turns() {
        let messages = vec![
            json!({"role": "system", "content": "You are SplitFire."}),
            json!({"role": "user", "content": [
                {"type": "text", "text": "What key is this?"},
                {"type": "image_url", "image_url": {"url": "data:..."}}
            ]}),
            json!({"role": "assistant", "content": "", "tool_calls": [
                {"id": "call_1", "type": "function",
                 "function": {"name": "analyze_audio", "arguments": "{\"path\":\"a.wav\"}"}}
            ]}),
            json!({"role": "tool", "tool_call_id": "call_1", "content": "Key: A minor"}),
            json!({"role": "assistant", "content": "A minor."}),
        ];
        let turns = to_turns(&messages).unwrap();
        assert_eq!(
            turns,
            vec![
                ChatTurn::System("You are SplitFire.".into()),
                ChatTurn::User(
                    "What key is this?\n[image_url omitted: the on-device model reads text only]"
                        .into()
                ),
                ChatTurn::Assistant {
                    content: String::new(),
                    tool_calls: vec![ToolCallRequest {
                        id: "call_1".into(),
                        function_name: "analyze_audio".into(),
                        arguments: "{\"path\":\"a.wav\"}".into(),
                    }],
                },
                ChatTurn::Tool {
                    tool_call_id: "call_1".into(),
                    content: "Key: A minor".into(),
                },
                ChatTurn::Assistant {
                    content: "A minor.".into(),
                    tool_calls: vec![],
                },
            ]
        );
        assert!(to_turns(&[json!({"role": "narrator", "content": "x"})]).is_err());
    }

    #[test]
    fn tools_become_definitions() {
        let tools = json!([
            {"type": "function", "function": {
                "name": "theory_chord", "description": "Spell a chord.",
                "parameters": {"type": "object", "properties": {"symbol": {"type": "string"}}}
            }},
            {"type": "function", "function": {"name": "no_params"}},
            {"type": "not-a-function"}
        ]);
        let defs = to_tools(&tools);
        assert_eq!(defs.len(), 2);
        assert_eq!(defs[0].name, "theory_chord");
        assert_eq!(defs[0].description, "Spell a chord.");
        let schema: serde_json::Value = serde_json::from_str(&defs[0].parameters_schema).unwrap();
        assert_eq!(schema["properties"]["symbol"]["type"], "string");
        assert_eq!(defs[1].parameters_schema, r#"{"type":"object"}"#);
    }
}
