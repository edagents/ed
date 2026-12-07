# Eda

Eda is a coding agent for your terminal and your editor, built on the [Ed SDK](https://github.com/edagents/ed). The command is `eda`.

It reads, searches, edits and runs code in your project, and asks before it changes a file or
runs a command. It works in any [Agent Client Protocol](https://agentclientprotocol.com)
editor. You bring the model: sign in with [Onde Inference](https://ondeinference.com), or use a
key of your own for any OpenAI API compatible endpoint.

## Install

```sh
brew install edagents/tap/eda                 # macOS and Linux
pip install ed-agent-cli                      # or: uvx --from ed-agent-cli eda
npm install -g @edagents/eda                  # or: npx @edagents/eda
dotnet tool install -g EdAgents.Eda           # needs .NET 8 or newer
```

On Windows with [Scoop](https://scoop.sh):

```sh
scoop bucket add edagents https://github.com/edagents/scoop-bucket
scoop install eda
```

Archives for macOS, Linux and Windows, with checksums, are on the
[releases page](https://github.com/edagents/ed/releases) (the `cli-v*` releases).

## Use

```sh
eda --login    # sign in with Onde in your browser
eda --setup    # or choose a provider and store a key of your own
eda            # terminal UI in the current directory
eda --acp      # what an editor runs
eda --a2a      # serve it to other agents over A2A
```

## What is sent to the model

Your prompts, the files the agent reads (including `.env` files if it reads them), search
results, command output and your project's `AGENTS.md` or `CLAUDE.md` go to the endpoint you
configure.

## Commit credit

When you ask Eda to commit, it ends the message with this line, so the commit credits it:

```
Co-Authored-By: Eda v<version> <noreply@edagents.dev>
```

The version is the one you run. No GitHub account is linked to the address, so GitHub shows the
name and nothing else. The line comes from the system prompt, so a model can forget it. Set
`EDA_COMMIT_TRAILER=off` to stop Eda from adding it.

## License

MIT OR Apache-2.0, like the rest of the [Ed SDK](https://github.com/edagents/ed). The source is in
`crates/ed-cli`.
