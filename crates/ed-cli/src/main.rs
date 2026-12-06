//! `eda`: a coding agent built on the Ed SDK. The ACP server and terminal UI are `ed-acp` and `ed-acp-tui`;
//! this crate holds only the prompt, the search tools and the command line.
//!
//! Run from a terminal it opens a TUI; launched by an editor (stdin not a TTY) or with `--acp`
//! it speaks ACP over stdio. Logs go to stderr (`RUST_LOG`).

mod profile;
mod search;

use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::Arc;

use ed_acp::{LlmConfig, OndeSignIn, ServeOptions, cli};
use ed_acp_tui::TuiConfig;

use profile::{Eda, INFO};

const USAGE: &str = "\
Usage: eda [--acp] [--a2a [--port <n>]] [--yolo] [--list-models] [--root <path>...] [--login] [--setup] [--version]

  (no args)      interactive terminal UI (when run from a terminal)
  --acp          speak ACP over stdio for an editor (default when stdin is not a terminal)
  --a2a          serve the agent over A2A (HTTP, 127.0.0.1:9999 unless --port is given)
  --port <n>     the port for --a2a
  --yolo         approve file edits and commands without asking
  --list-models  list the models the configured endpoint serves, then exit
  --root <path>  add an extra workspace root (repeatable; terminal UI only)
  --login        sign in with Onde in your browser
  --setup        choose a provider and store an API key of your own
  --version      print the version
";

#[derive(Debug, Default, PartialEq)]
struct Args {
    help: bool,
    version: bool,
    acp: bool,
    a2a: bool,
    port: Option<u16>,
    yolo: bool,
    setup: bool,
    login: bool,
    list_models: bool,
    roots: Vec<PathBuf>,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> anyhow::Result<Args> {
    let mut parsed = Args::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => parsed.help = true,
            "-V" | "--version" => parsed.version = true,
            "--acp" => parsed.acp = true,
            "--a2a" => parsed.a2a = true,
            "--port" => {
                let port = args.next().and_then(|p| p.parse().ok());
                let Some(port) = port else {
                    anyhow::bail!("--port requires a port number\n\n{USAGE}");
                };
                parsed.port = Some(port);
            }
            "--yolo" => parsed.yolo = true,
            "--setup" => parsed.setup = true,
            "--login" => parsed.login = true,
            "--list-models" => parsed.list_models = true,
            "--root" => {
                let Some(path) = args.next() else {
                    anyhow::bail!("--root requires a path\n\n{USAGE}");
                };
                parsed.roots.push(PathBuf::from(path));
            }
            bad => anyhow::bail!("unknown argument {bad}\n\n{USAGE}"),
        }
    }
    if parsed.login && (parsed.setup || parsed.list_models) {
        anyhow::bail!("--login can't be combined with --setup or --list-models\n\n{USAGE}");
    }
    Ok(parsed)
}

/// `--root` paths made absolute, each checked to be a directory.
fn resolve_roots(roots: Vec<PathBuf>) -> anyhow::Result<Vec<PathBuf>> {
    roots
        .into_iter()
        .map(|path| {
            let path = std::path::absolute(&path)?;
            if !path.is_dir() {
                anyhow::bail!("--root {} is not a directory", path.display());
            }
            Ok(path)
        })
        .collect()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = parse_args(std::env::args().skip(1))?;
    if args.help {
        print!("{USAGE}");
        return Ok(());
    }
    if args.version {
        println!("{} {}", INFO.name, INFO.version);
        return Ok(());
    }
    let mut options = ServeOptions::from_env(&INFO);
    options.yolo |= args.yolo;
    // `--setup` and `--login` win over `--acp` and `--a2a`: an editor that runs a terminal
    // sign-in appends the flag to the arguments it already starts the agent with.
    if args.setup {
        cli::setup(&INFO).await?;
    } else if args.login {
        OndeSignIn::new(INFO).login_in_terminal().await?;
    } else if args.list_models {
        cli::list_models(&INFO).await?;
    } else if args.a2a {
        cli::init_logging();
        let mut a2a = ed_a2a::A2aOptions {
            auto_approve: options.yolo,
            bearer_token: std::env::var(INFO.env.var("A2A_TOKEN")).ok(),
            public_url: std::env::var(INFO.env.var("A2A_PUBLIC_URL")).ok(),
            ..ed_a2a::A2aOptions::default()
        };
        if let Some(port) = args.port {
            a2a.bind.set_port(port);
        }
        ed_a2a::serve_http(Arc::new(Eda), a2a).await?;
    } else if args.acp || !std::io::stdin().is_terminal() {
        if !args.roots.is_empty() {
            anyhow::bail!("--root is only supported in the terminal UI\n\n{USAGE}");
        }
        cli::init_logging();
        ed_acp::serve_stdio(Arc::new(Eda), options).await?;
    } else {
        let roots = resolve_roots(args.roots)?;
        let llm = LlmConfig::from_env(&INFO.env);
        if llm.api_key.is_none() {
            // Exit 0: package validators launch the bare executable and expect success.
            eprintln!(
                "No API key configured. Run `{0} --login` to sign in with Onde, or `{0} --setup` to store a key of your own.",
                INFO.name
            );
            return Ok(());
        }
        let mut tui = TuiConfig::current_exe(INFO.name, options.yolo)?;
        tui.env.push((INFO.env.var("SURFACE"), "tui".to_string()));
        tui.model_label = format!("{} · {}", llm.provider.name(), llm.model);
        tui.extra_roots = roots;
        ed_acp_tui::run(tui).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> anyhow::Result<Args> {
        parse_args(args.iter().map(ToString::to_string))
    }

    #[test]
    fn setup_parses_after_acp() {
        let args = parse(&["--acp", "--setup"]).unwrap();
        assert!(args.acp && args.setup);
    }

    #[test]
    fn login_parses_after_acp() {
        let args = parse(&["--acp", "--login"]).unwrap();
        assert!(args.acp && args.login);
    }

    #[test]
    fn login_excludes_setup_and_list_models() {
        assert!(parse(&["--login"]).unwrap().login);
        assert!(parse(&["--login", "--setup"]).is_err());
        assert!(parse(&["--login", "--list-models"]).is_err());
    }

    #[test]
    fn a2a_takes_a_port() {
        let args = parse(&["--a2a", "--port", "9100"]).unwrap();
        assert!(args.a2a);
        assert_eq!(args.port, Some(9100));
        assert!(parse(&["--a2a", "--port", "x"]).is_err());
    }

    #[test]
    fn unknown_arguments_and_a_bare_root_are_errors() {
        assert!(parse(&["--nope"]).is_err());
        assert!(parse(&["--root"]).is_err());
        assert_eq!(
            parse(&["--root", "a", "--root", "b"]).unwrap().roots,
            [PathBuf::from("a"), PathBuf::from("b")]
        );
    }
}
