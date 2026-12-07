# Eda

Eda is a coding agent for your terminal and your editor, built on the
[Ed SDK](https://github.com/edagents/ed). The command is `eda`.

```sh
npm install -g @edagents/eda      # or run it once: npx @edagents/eda
eda --login                       # sign in with Onde in your browser
eda                               # terminal UI in the current directory
eda --acp                         # what an editor runs
```

This package starts a native binary that comes from one of the `@edagents/eda-<os>-<cpu>`
packages: macOS, Linux (glibc 2.35 or newer) and Windows, on x64 and arm64. They are optional
dependencies, so don't install with `--omit=optional`.

An editor starts the launcher with its own `PATH`. If `node` comes from a version manager and the
editor can't find it, set the editor's command to the full path of `node` with
`<global node_modules>/@edagents/eda/bin/eda.js` as the first argument.

Prompts, the files the agent reads, search results and command output go to the model endpoint
you configure. See the [full README](https://github.com/edagents/ed/blob/main/packaging/eda/README.md).

## License

MIT OR Apache-2.0.
