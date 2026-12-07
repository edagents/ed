#!/usr/bin/env node
"use strict";

// Finds the native `eda` for this machine and runs it. Everything else is the binary's job.
const { spawn } = require("node:child_process");

const name = `@edagents/eda-${process.platform}-${process.arch}`;
const exe = process.platform === "win32" ? "eda.exe" : "eda";

let binary;
try {
  binary = require.resolve(`${name}/bin/${exe}`);
} catch {
  console.error(
    `eda: ${name} is not installed. Either ${process.platform}-${process.arch} is not supported, ` +
      "or npm skipped optional dependencies (--omit=optional).",
  );
  process.exit(1);
}

const child = spawn(binary, process.argv.slice(2), { stdio: "inherit" });

// An editor stops `eda --acp` by signalling the process it started, which is this one.
const signals = ["SIGINT", "SIGTERM", "SIGHUP"];
const forward = (signal) => child.kill(signal);
for (const signal of signals) process.on(signal, forward);

child.on("error", (error) => {
  console.error(`eda: could not start ${binary}: ${error.message}`);
  process.exit(1);
});

child.on("exit", (code, signal) => {
  if (!signal) process.exit(code);
  // End the same way the binary did.
  process.removeListener(signal, forward);
  process.kill(process.pid, signal);
});
