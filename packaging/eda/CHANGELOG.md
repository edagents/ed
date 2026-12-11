# Changelog

## 0.2.0

- Install as a .NET tool: `dotnet tool install -g EdAgents.Eda`.
- Install with npm: `npm install -g @edagents/eda`, or run it with `npx @edagents/eda`.
- Install on Windows with Scoop, from the `edagents/scoop-bucket` bucket.
- The agent is called Eda. It was Ed, which the model mixed up with the SDK. The command, the
  config directory and the `EDA_*` variables don't change.
- Sign in with Onde in the browser: Zed and Android Studio show a "Sign in with Onde" button, and
  `eda --login` does the same from a terminal. Xcode showed no button when tried, so run
  `eda --login` once before using Eda there. `eda --setup` stays for a key
  of your own, and an `EDA_PROVIDER` in the environment keeps the old behaviour.
- Commits Eda helps write end with `Co-Authored-By: Eda v<version> <noreply@edagents.dev>`. Set
  `EDA_COMMIT_TRAILER=off` to turn it off.

## 0.1.0

First release.

- Terminal UI and ACP agent (`eda --acp`).
- Serves itself over A2A (`eda --a2a`) and can message A2A peers listed in `EDA_A2A_PEERS`.
- Reads, searches, edits and runs code, asking before it changes anything.
- Works with an Onde Inference key or an OpenAI API compatible endpoint (`eda --setup`).
