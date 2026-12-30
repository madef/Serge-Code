use super::{clip, display, first_line, resolve_read, text_arg, ToolContext, ToolOutput};
use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::WalkBuilder;
use serde_json::Value;
use std::path::{Path, PathBuf};

const MAX_FILES: usize = 300;
const MAX_GREP_FILE: u64 = 2 * 1024 * 1024;
const MAX_MATCHES: usize = 1000;

/// Walks a folder, without the Git data and without what the context keeps
/// closed (the configuration of Serge Code, where the keys are).
fn walker(base: &Path, denied: &[PathBuf]) -> ignore::Walk {
    let denied = denied.to_vec();
    WalkBuilder::new(base)
        .hidden(false)
        .require_git(false)
        .filter_entry(move |entry| entry.file_name() != ".git" && !denied.iter().any(|d| entry.path().starts_with(d)))
        .build()
}

/// A pattern without a slash matches at any depth, as people expect of "*.rs".
fn glob_set(pattern: &str) -> Result<GlobSet, String> {
    let mut builder = GlobSetBuilder::new();
    let add = |b: &mut GlobSetBuilder, p: &str| Glob::new(p).map(|g| { b.add(g); }).map_err(|e| format!("invalid pattern: {e}"));
    add(&mut builder, pattern)?;
    if !pattern.contains('/') {
        add(&mut builder, &format!("**/{pattern}"))?;
    }
    builder.build().map_err(|e| format!("invalid pattern: {e}"))
}

pub async fn glob(ctx: &ToolContext, args: &Value) -> ToolOutput {
    let Some(pattern) = text_arg(args, &["pattern"]) else {
        return ToolOutput::error("missing \"pattern\"");
    };
    let base = match resolve_read(ctx, text_arg(args, &["path"]).unwrap_or(".")) {
        Ok(path) => path,
        Err(message) => return ToolOutput::error(message),
    };
    let set = match glob_set(pattern) {
        Ok(set) => set,
        Err(message) => return ToolOutput::error(message),
    };
    let ctx = ctx.clone();
    let pattern = pattern.to_string();
    tokio::task::spawn_blocking(move || {
        let mut found: Vec<PathBuf> = Vec::new();
        for entry in walker(&base, &ctx.denied).flatten() {
            if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let rel = entry.path().strip_prefix(&base).unwrap_or(entry.path());
            if set.is_match(rel) {
                found.push(entry.path().to_path_buf());
            }
        }
        found.sort();
        let count = found.len();
        let mut out: Vec<String> = found.iter().take(MAX_FILES).map(|p| display(&ctx, p)).collect();
        if count > MAX_FILES {
            out.push(format!("[… {} more files; narrow the pattern]", count - MAX_FILES));
        }
        if count == 0 {
            out.push("[no file matches]".into());
        }
        ToolOutput::ok(out.join("\n"), format!("{pattern}: {count} files"))
    })
    .await
    .unwrap_or_else(|e| ToolOutput::error(format!("search failed: {e}")))
}

pub async fn grep(ctx: &ToolContext, args: &Value) -> ToolOutput {
    let Some(pattern) = text_arg(args, &["pattern"]) else {
        return ToolOutput::error("missing \"pattern\"");
    };
    let base = match resolve_read(ctx, text_arg(args, &["path"]).unwrap_or(".")) {
        Ok(path) => path,
        Err(message) => return ToolOutput::error(message),
    };
    let regex = match regex::RegexBuilder::new(pattern).case_insensitive(args["ignore_case"].as_bool().unwrap_or(false)).build() {
        Ok(regex) => regex,
        Err(e) => return ToolOutput::error(format!("invalid regular expression: {e}")),
    };
    let filter = match text_arg(args, &["glob"]).map(glob_set).transpose() {
        Ok(filter) => filter,
        Err(message) => return ToolOutput::error(message),
    };
    let max = args["max_results"].as_u64().map(|m| m as usize).filter(|m| *m > 0).unwrap_or(200).min(MAX_MATCHES);
    let ctx = ctx.clone();
    let pattern = pattern.to_string();
    tokio::task::spawn_blocking(move || {
        let mut lines: Vec<String> = Vec::new();
        let mut matches = 0usize;
        let mut files = 0usize;
        'walk: for entry in walker(&base, &ctx.denied).flatten() {
            if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let path = entry.path();
            if let Some(filter) = &filter {
                if !filter.is_match(path.strip_prefix(&base).unwrap_or(path)) {
                    continue;
                }
            }
            if entry.metadata().map(|m| m.len() > MAX_GREP_FILE).unwrap_or(true) {
                continue;
            }
            let Ok(bytes) = std::fs::read(path) else { continue };
            if bytes.iter().take(8192).any(|b| *b == 0) {
                continue;
            }
            let text = String::from_utf8_lossy(&bytes);
            let mut hit = false;
            for (index, line) in text.lines().enumerate() {
                if regex.is_match(line) {
                    hit = true;
                    matches += 1;
                    if lines.len() < max {
                        lines.push(format!("{}:{}: {}", display(&ctx, path), index + 1, first_line(line.trim_end(), 300)));
                    } else {
                        files += 1;
                        break 'walk;
                    }
                }
            }
            if hit {
                files += 1;
            }
        }
        if matches == 0 {
            return ToolOutput::ok("[no match]", format!("{}: no match", first_line(&pattern, 60)));
        }
        let more = matches > lines.len();
        let mut out = lines.join("\n");
        if more {
            out.push_str(&format!("\n[stopped at {max} matches; narrow the search]"));
        }
        ToolOutput::ok(clip(&out), format!("{}: {}{} matches in {files} files", first_line(&pattern, 60), matches.min(max), if more { "+" } else { "" }))
    })
    .await
    .unwrap_or_else(|e| ToolOutput::error(format!("search failed: {e}")))
}

#[cfg(test)]
mod tests {
    use super::super::test_context;
    use super::*;
    use serde_json::json;

    fn project() -> (tempfile::TempDir, ToolContext) {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        std::fs::create_dir_all(ctx.cwd.join("src/deep")).unwrap();
        std::fs::create_dir_all(ctx.cwd.join("target")).unwrap();
        std::fs::write(ctx.cwd.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(ctx.cwd.join("src/main.rs"), "fn main() {\n    hello();\n}\n").unwrap();
        std::fs::write(ctx.cwd.join("src/deep/lib.rs"), "pub fn hello() {}\n").unwrap();
        std::fs::write(ctx.cwd.join("target/built.rs"), "fn hello() {}\n").unwrap();
        std::fs::write(ctx.cwd.join("notes.md"), "Hello there\n").unwrap();
        (dir, ctx)
    }

    #[tokio::test]
    async fn glob_skips_what_git_ignores() {
        let (_dir, ctx) = project();
        let out = glob(&ctx, &json!({"pattern": "*.rs"})).await;
        assert!(out.ok);
        assert_eq!(out.content, "src/deep/lib.rs\nsrc/main.rs");
        let none = glob(&ctx, &json!({"pattern": "*.py"})).await;
        assert!(none.content.contains("no file"));
    }

    #[tokio::test]
    async fn grep_reports_path_and_line() {
        let (_dir, ctx) = project();
        let out = grep(&ctx, &json!({"pattern": "hello\\("})).await;
        assert!(out.content.contains("src/main.rs:2:     hello();") || out.content.contains("src/main.rs:2: "), "{}", out.content);
        assert!(out.content.contains("src/deep/lib.rs:1:"));
        assert!(!out.content.contains("target/"));
        let md = grep(&ctx, &json!({"pattern": "hello", "ignore_case": true, "glob": "*.md"})).await;
        assert_eq!(md.content, "notes.md:1: Hello there");
        assert!(!grep(&ctx, &json!({"pattern": "("})).await.ok);
    }
}
