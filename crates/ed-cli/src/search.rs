//! `search_text` and `find_files`: read-only search over the session's roots.
//!
//! Without them the model searches with `run_command`, and a user who answers "always allow" to
//! stop the prompts has then approved every command. These tools never ask, cannot write, stay
//! inside the roots, skip hidden and ignored files, and do not follow symlinks.

use std::path::{Path, PathBuf};

use agent_client_protocol::schema::v1::{ToolCallLocation, ToolKind};
use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use ed_acp::{
    DescribeCtx, ToolCtx, ToolOutcome, Toolset, absolutize, function_def, resolve_in, truncate,
};
use globset::{GlobBuilder, GlobMatcher};
use ignore::WalkBuilder;
use regex::RegexBuilder;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const SEARCH_TEXT: &str = "search_text";
const FIND_FILES: &str = "find_files";

const MAX_MATCHES: usize = 200;
const MAX_LINE_CHARS: usize = 300;
const MAX_FILE_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct SearchTools;

#[derive(Debug, Deserialize)]
struct SearchArgs {
    pattern: String,
    path: Option<String>,
    glob: Option<String>,
    #[serde(default)]
    ignore_case: bool,
    root: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FindArgs {
    glob: String,
    path: Option<String>,
    root: Option<String>,
}

#[async_trait]
impl Toolset for SearchTools {
    fn definitions(&self) -> Vec<Value> {
        let root = json!({
            "type": "string",
            "description": "Workspace root to search: absolute path of a session root or a directory beneath one. Defaults to the working directory."
        });
        let path = json!({ "type": "string", "description": "File or directory to search in" });
        vec![
            function_def(
                SEARCH_TEXT,
                "Search file contents with a regular expression. Returns `path:line: text`. Skips hidden, ignored, binary and very large files.",
                json!({
                    "type": "object",
                    "properties": {
                        "pattern": { "type": "string", "description": "Rust regular expression" },
                        "path": path,
                        "glob": { "type": "string", "description": "Only files matching this glob, e.g. *.rs or src/**/*.ts" },
                        "ignore_case": { "type": "boolean" },
                        "root": root
                    },
                    "required": ["pattern"]
                }),
            ),
            function_def(
                FIND_FILES,
                "Find files by glob, e.g. *.toml or src/**/*.rs. Skips hidden and ignored files.",
                json!({
                    "type": "object",
                    "properties": { "glob": { "type": "string" }, "path": path, "root": root },
                    "required": ["glob"]
                }),
            ),
        ]
    }

    fn handles(&self, name: &str) -> bool {
        name == SEARCH_TEXT || name == FIND_FILES
    }

    fn describe(
        &self,
        name: &str,
        args: &Value,
        ctx: &DescribeCtx<'_>,
    ) -> (String, ToolKind, Vec<ToolCallLocation>) {
        let text = |key: &str| args.get(key).and_then(Value::as_str);
        let base = ed_acp::tools::base_for(ctx.cwd, ctx.roots, text("root"))
            .unwrap_or_else(|_| ctx.cwd.to_path_buf());
        let target = text("path").map_or_else(|| base.clone(), |path| resolve_in(&base, path));
        let title = match name {
            SEARCH_TEXT => format!("Search for `{}`", text("pattern").unwrap_or_default()),
            _ => format!("Find `{}`", text("glob").unwrap_or_default()),
        };
        (
            title,
            ToolKind::Search,
            vec![ToolCallLocation::new(absolutize(&target))],
        )
    }

    async fn execute(
        &self,
        ctx: &ToolCtx,
        _tool_call_id: &str,
        name: &str,
        args: Value,
    ) -> Result<ToolOutcome> {
        let roots: Vec<PathBuf> = std::iter::once(&ctx.cwd)
            .chain(&ctx.roots)
            .cloned()
            .collect();
        let cancel = ctx.cancel.clone();
        let output = match name {
            SEARCH_TEXT => {
                let args: SearchArgs = serde_json::from_value(args)?;
                let base = ctx.base_for(args.root.as_deref())?;
                tokio::task::spawn_blocking(move || search_text(&roots, &base, &args, &cancel))
                    .await??
            }
            FIND_FILES => {
                let args: FindArgs = serde_json::from_value(args)?;
                let base = ctx.base_for(args.root.as_deref())?;
                tokio::task::spawn_blocking(move || find_files(&roots, &base, &args, &cancel))
                    .await??
            }
            other => return Err(anyhow!("unknown tool `{other}`")),
        };
        Ok(ToolOutcome::ok(truncate(output)))
    }
}

/// Where to search: `path` under `base`, resolved through symlinks and required to be inside
/// one of the roots.
fn target(roots: &[PathBuf], base: &Path, path: Option<&str>) -> Result<PathBuf> {
    let wanted = path.map_or_else(|| base.to_path_buf(), |path| resolve_in(base, path));
    let real = wanted
        .canonicalize()
        .with_context(|| format!("cannot open {}", wanted.display()))?;
    let inside = roots
        .iter()
        .filter_map(|root| root.canonicalize().ok())
        .any(|root| real.starts_with(root));
    if !inside {
        bail!("{} is outside the workspace roots", wanted.display());
    }
    Ok(real)
}

fn matcher(glob: &str) -> Result<GlobMatcher> {
    // A glob without a slash matches file names at any depth.
    let glob = if glob.contains('/') {
        glob.to_string()
    } else {
        format!("**/{glob}")
    };
    Ok(GlobBuilder::new(&glob)
        .literal_separator(true)
        .build()?
        .compile_matcher())
}

/// Every searchable file under `start`, with its path relative to `start` for display.
fn files(start: &Path) -> impl Iterator<Item = (PathBuf, String)> + '_ {
    WalkBuilder::new(start)
        .require_git(false)
        .sort_by_file_path(Path::cmp)
        .build()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .map(move |entry| {
            let path = entry.into_path();
            let shown = match path.strip_prefix(start) {
                Ok(rest) if !rest.as_os_str().is_empty() => rest,
                // `start` is the file itself.
                _ => path.file_name().map_or(path.as_path(), Path::new),
            };
            let shown = shown.to_string_lossy().replace('\\', "/");
            (path, shown)
        })
}

fn search_text(
    roots: &[PathBuf],
    base: &Path,
    args: &SearchArgs,
    cancel: &CancellationToken,
) -> Result<String> {
    let pattern = RegexBuilder::new(&args.pattern)
        .case_insensitive(args.ignore_case)
        .build()?;
    let only = args.glob.as_deref().map(matcher).transpose()?;
    let start = target(roots, base, args.path.as_deref())?;
    let mut matches = Vec::new();
    for (path, shown) in files(&start) {
        if cancel.is_cancelled() {
            bail!("cancelled");
        }
        if only.as_ref().is_some_and(|only| !only.is_match(&shown)) {
            continue;
        }
        if path
            .metadata()
            .map_or(true, |meta| meta.len() > MAX_FILE_BYTES)
        {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if bytes.contains(&0) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        for (index, line) in text.lines().enumerate() {
            if !pattern.is_match(line) {
                continue;
            }
            if matches.len() == MAX_MATCHES {
                matches.push(format!("[stopped at {MAX_MATCHES} matches]"));
                return Ok(matches.join("\n"));
            }
            let line: String = line.chars().take(MAX_LINE_CHARS).collect();
            matches.push(format!("{shown}:{}: {line}", index + 1));
        }
    }
    Ok(listed(matches, &start))
}

fn find_files(
    roots: &[PathBuf],
    base: &Path,
    args: &FindArgs,
    cancel: &CancellationToken,
) -> Result<String> {
    let wanted = matcher(&args.glob)?;
    let start = target(roots, base, args.path.as_deref())?;
    let mut found = Vec::new();
    for (_, shown) in files(&start) {
        if cancel.is_cancelled() {
            bail!("cancelled");
        }
        if !wanted.is_match(&shown) {
            continue;
        }
        if found.len() == MAX_MATCHES {
            found.push(format!("[stopped at {MAX_MATCHES} files]"));
            break;
        }
        found.push(shown);
    }
    Ok(listed(found, &start))
}

/// Paths in the output are relative to the directory searched, so say which one it was.
fn listed(lines: Vec<String>, start: &Path) -> String {
    if lines.is_empty() {
        format!("No matches in {}", start.display())
    } else {
        format!("In {}:\n{}", start.display(), lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use ed_acp_testkit::temp_dir;

    use super::*;

    fn workspace() -> PathBuf {
        let root = temp_dir("eda-search");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "fn needle() {}\n").unwrap();
        std::fs::write(root.join("notes.md"), "a Needle here\n").unwrap();
        std::fs::write(root.join("target/out.rs"), "needle\n").unwrap();
        std::fs::write(root.join(".env"), "needle=secret\n").unwrap();
        std::fs::write(root.join("blob.bin"), b"needle\0").unwrap();
        std::fs::write(root.join(".gitignore"), "target/\n").unwrap();
        root
    }

    fn search(root: &Path, args: Value) -> Result<String> {
        let args: SearchArgs = serde_json::from_value(args)?;
        search_text(
            &[root.to_path_buf()],
            root,
            &args,
            &CancellationToken::new(),
        )
    }

    #[test]
    fn skips_ignored_hidden_and_binary_files() {
        let root = workspace();
        let out = search(&root, json!({"pattern": "needle"})).unwrap();
        assert!(out.contains("src/lib.rs:1: fn needle() {}"), "{out}");
        for skipped in ["target", ".env", "blob.bin", "notes.md"] {
            assert!(!out.contains(skipped), "{skipped}: {out}");
        }
    }

    #[test]
    fn narrows_by_glob_case_and_path() {
        let root = workspace();
        let out = search(
            &root,
            json!({"pattern": "needle", "ignore_case": true, "glob": "*.md"}),
        )
        .unwrap();
        assert!(
            out.contains("notes.md:1:") && !out.contains("lib.rs"),
            "{out}"
        );
        let out = search(&root, json!({"pattern": "needle", "path": "src/lib.rs"})).unwrap();
        assert!(out.contains("lib.rs:1:"), "{out}");
    }

    #[test]
    fn cannot_leave_the_roots() {
        let root = workspace();
        let outside = temp_dir("eda-search-outside");
        std::fs::write(outside.join("secret.txt"), "needle\n").unwrap();
        let name = outside.file_name().unwrap().to_str().unwrap();
        for path in [outside.display().to_string(), format!("../{name}")] {
            let error = search(&root, json!({"pattern": "needle", "path": path})).unwrap_err();
            assert!(error.to_string().contains("outside"), "{error}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_symlinks_out_of_the_roots() {
        let root = workspace();
        let outside = temp_dir("eda-search-linked");
        std::fs::write(outside.join("secret.txt"), "linked-secret\n").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        let out = search(&root, json!({"pattern": "linked-secret"})).unwrap();
        assert!(out.starts_with("No matches"), "{out}");
        assert!(search(&root, json!({"pattern": "x", "path": "link"})).is_err());
    }

    #[test]
    fn finds_files_and_stops_at_the_cap() {
        let root = workspace();
        let find = |glob: &str| {
            let args = FindArgs {
                glob: glob.to_string(),
                path: None,
                root: None,
            };
            find_files(
                std::slice::from_ref(&root),
                &root,
                &args,
                &CancellationToken::new(),
            )
            .unwrap()
        };
        assert!(find("*.rs").ends_with("src/lib.rs"));
        assert!(find("src/*.rs").ends_with("src/lib.rs"));
        for index in 0..=MAX_MATCHES {
            std::fs::write(root.join(format!("{index}.txt")), "").unwrap();
        }
        assert!(find("*.txt").ends_with(&format!("[stopped at {MAX_MATCHES} files]")));
    }
}
