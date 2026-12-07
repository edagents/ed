# Eda

Eda is a coding agent for your terminal and your editor, built on the
[Ed SDK](https://github.com/edagents/ed). The command is `eda`.

```sh
dotnet tool install -g EdAgents.Eda
eda --login    # sign in with Onde in your browser
eda            # terminal UI in the current directory
eda --acp      # what an editor runs
```

The package holds native binaries for macOS, Linux (glibc 2.35 or newer) and Windows, on x64 and
arm64, with a small launcher that needs the .NET 8 runtime or newer.

Prompts, the files the agent reads, search results and command output go to the model endpoint
you configure. See the [full README](https://github.com/edagents/ed/blob/main/packaging/eda/README.md).

## License

MIT OR Apache-2.0.
