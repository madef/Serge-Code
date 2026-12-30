use super::{display, resolve, resolve_read, text_arg, ToolContext, ToolOutput};
use serde_json::Value;

const DEFAULT_LINES: usize = 2000;
const MAX_LINE: usize = 2000;
const MAX_FILE: u64 = 20 * 1024 * 1024;
/// Bytes one read returns at most, about 25 000 tokens.
const MAX_READ: usize = 100_000;

pub async fn read_file(ctx: &ToolContext, args: &Value) -> ToolOutput {
    let Some(raw) = text_arg(args, &["path", "file_path"]) else {
        return ToolOutput::error("missing \"path\"");
    };
    let path = match resolve_read(ctx, raw) {
        Ok(path) => path,
        Err(message) => return ToolOutput::error(message),
    };
    let shown = display(ctx, &path);
    match tokio::fs::metadata(&path).await {
        Err(e) => return ToolOutput::error(format!("{shown}: {e}")),
        Ok(meta) if meta.is_dir() => return ToolOutput::error(format!("{shown} is a directory; use list_dir")),
        // A pipe or a device would never end.
        Ok(meta) if !meta.is_file() => return ToolOutput::error(format!("{shown} is not a regular file")),
        Ok(meta) if meta.len() > MAX_FILE => return ToolOutput::error(format!("{shown} is too large to read ({} bytes)", meta.len())),
        Ok(_) => {}
    }
    let bytes = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(e) => return ToolOutput::error(format!("{shown}: {e}")),
    };
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return ToolOutput::error(format!("{shown} is a binary file"));
    }
    let text = String::from_utf8_lossy(&bytes);
    let offset = args["offset"].as_u64().unwrap_or(1).max(1) as usize;
    let limit = args["limit"].as_u64().map(|l| l as usize).filter(|l| *l > 0).unwrap_or(DEFAULT_LINES).min(DEFAULT_LINES);
    let total = text.lines().count();
    let mut out = String::new();
    let mut shown_lines = 0;
    for (index, line) in text.lines().enumerate().skip(offset - 1).take(limit) {
        let line = if line.chars().count() > MAX_LINE {
            let cut: String = line.chars().take(MAX_LINE).collect();
            format!("{cut}… [line cut]")
        } else {
            line.to_string()
        };
        // One read never brings more than a model can hold: the rest is read with offset.
        if shown_lines > 0 && out.len() + line.len() > MAX_READ {
            break;
        }
        out.push_str(&format!("{:>6}\t{}\n", index + 1, line));
        shown_lines += 1;
    }
    if total == 0 {
        out.push_str("[the file is empty]\n");
    } else if shown_lines == 0 {
        out.push_str(&format!("[the file has {total} lines; offset {offset} is past the end]\n"));
    } else if offset - 1 + shown_lines < total {
        out.push_str(&format!("[lines {offset} to {} of {total}; use offset to read further]\n", offset - 1 + shown_lines));
    }
    ToolOutput::ok(out, format!("{shown} ({shown_lines} lines)"))
}

pub async fn view_image(ctx: &ToolContext, args: &Value) -> ToolOutput {
    let Some(raw) = text_arg(args, &["path", "file_path"]) else {
        return ToolOutput::error("missing \"path\"");
    };
    let path = match resolve_read(ctx, raw) {
        Ok(path) => path,
        Err(message) => return ToolOutput::error(message),
    };
    let shown = display(ctx, &path);
    let media_type = crate::provider::media_type_of(&shown);
    if !media_type.starts_with("image/") {
        return ToolOutput::error(format!("{shown} is not an image this tool can show (PNG, JPEG, GIF, WebP)"));
    }
    match tokio::fs::metadata(&path).await {
        Err(e) => return ToolOutput::error(format!("{shown}: {e}")),
        Ok(meta) if meta.len() > 10 * 1024 * 1024 => return ToolOutput::error(format!("{shown} is too large to show ({} bytes)", meta.len())),
        Ok(_) => {}
    }
    let mut output = ToolOutput::ok(format!("{shown} is shown to you after the results of this step."), format!("{shown} shown"));
    output.images.push(crate::provider::Attachment { name: shown, media_type: media_type.to_string(), path });
    output
}

/// Appends a fact to the memory file of the project or of the user.
pub async fn remember(ctx: &ToolContext, args: &Value) -> ToolOutput {
    let Some(text) = text_arg(args, &["text"]).map(str::trim).filter(|t| !t.is_empty()) else {
        return ToolOutput::error("missing \"text\"");
    };
    let file = match (args["scope"].as_str(), &ctx.memory_dir) {
        (Some("user"), Some(dir)) => dir.join("memory.md"),
        _ => ctx.cwd.join(".serge-code/memory.md"),
    };
    if let Some(parent) = file.parent() {
        if let Err(e) = tokio::fs::create_dir_all(parent).await {
            return ToolOutput::error(format!("{}: {e}", parent.display()));
        }
    }
    // The project's memory is a file of the project: it obeys the same rule as any write.
    let file = if args["scope"].as_str() == Some("user") && ctx.memory_dir.is_some() {
        file
    } else {
        match resolve(ctx, &file.to_string_lossy()) {
            Ok(file) => file,
            Err(message) => return ToolOutput::error(message),
        }
    };
    let mut existing = match tokio::fs::read_to_string(&file).await {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        // Unreadable is not empty: writing would erase what is there.
        Err(e) => return ToolOutput::error(format!("{}: {e}", file.display())),
    };
    if existing.contains(text) {
        return ToolOutput::ok("Already remembered.", "already remembered");
    }
    if !existing.is_empty() && !existing.ends_with('\n') {
        existing.push('\n');
    }
    existing.push_str(&format!("- {}\n", text.replace('\n', " ")));
    match tokio::fs::write(&file, existing).await {
        Ok(()) => ToolOutput::ok("Remembered.", format!("remembered in {}", display(ctx, &file))),
        Err(e) => ToolOutput::error(format!("{}: {e}", file.display())),
    }
}

pub async fn list_dir(ctx: &ToolContext, args: &Value) -> ToolOutput {
    let raw = text_arg(args, &["path"]).unwrap_or(".");
    let path = match resolve_read(ctx, raw) {
        Ok(path) => path,
        Err(message) => return ToolOutput::error(message),
    };
    let shown = display(ctx, &path);
    let mut reader = match tokio::fs::read_dir(&path).await {
        Ok(reader) => reader,
        Err(e) => return ToolOutput::error(format!("{shown}: {e}")),
    };
    let mut names = Vec::new();
    while let Ok(Some(entry)) = reader.next_entry().await {
        let mut name = entry.file_name().to_string_lossy().to_string();
        if entry.file_type().await.map(|t| t.is_dir()).unwrap_or(false) {
            name.push('/');
        }
        names.push(name);
    }
    names.sort();
    let count = names.len();
    let mut out = names.into_iter().take(500).collect::<Vec<_>>().join("\n");
    if count > 500 {
        out.push_str(&format!("\n[… {} more entries]", count - 500));
    }
    if count == 0 {
        out = "[empty directory]".into();
    }
    ToolOutput::ok(out, format!("{shown} ({count} entries)"))
}

pub async fn write_file(ctx: &ToolContext, args: &Value) -> ToolOutput {
    let Some(raw) = text_arg(args, &["path", "file_path"]) else {
        return ToolOutput::error("missing \"path\"");
    };
    let Some(content) = text_arg(args, &["content"]) else {
        return ToolOutput::error("missing \"content\"");
    };
    let path = match resolve(ctx, raw) {
        Ok(path) => path,
        Err(message) => return ToolOutput::error(message),
    };
    let shown = display(ctx, &path);
    if path.is_dir() {
        return ToolOutput::error(format!("{shown} is a directory"));
    }
    let existed = path.exists();
    if let Some(parent) = path.parent() {
        if let Err(e) = tokio::fs::create_dir_all(parent).await {
            return ToolOutput::error(format!("{}: {e}", parent.display()));
        }
    }
    if let Err(e) = tokio::fs::write(&path, content).await {
        return ToolOutput::error(format!("{shown}: {e}"));
    }
    let lines = content.lines().count();
    let verb = if existed { "replaced" } else { "created" };
    ToolOutput::ok(format!("{shown} {verb} ({lines} lines)"), format!("{shown} {verb}, {lines} lines"))
}

pub async fn edit_file(ctx: &ToolContext, args: &Value) -> ToolOutput {
    let Some(raw) = text_arg(args, &["path", "file_path"]) else {
        return ToolOutput::error("missing \"path\"");
    };
    let (Some(old), Some(new)) = (text_arg(args, &["old_string", "old_str"]), text_arg(args, &["new_string", "new_str"])) else {
        return ToolOutput::error("missing \"old_string\" or \"new_string\"");
    };
    let replace_all = args["replace_all"].as_bool().unwrap_or(false);
    let path = match resolve(ctx, raw) {
        Ok(path) => path,
        Err(message) => return ToolOutput::error(message),
    };
    let shown = display(ctx, &path);
    match tokio::fs::metadata(&path).await {
        Ok(meta) if !meta.is_file() => return ToolOutput::error(format!("{shown} is not a regular file")),
        Ok(meta) if meta.len() > MAX_FILE => return ToolOutput::error(format!("{shown} is too large to edit ({} bytes)", meta.len())),
        _ => {}
    }
    let text = match tokio::fs::read_to_string(&path).await {
        Ok(text) => text,
        Err(e) => return ToolOutput::error(format!("{shown}: {e}")),
    };
    if old.is_empty() {
        return ToolOutput::error("old_string is empty; use write_file to create a file");
    }
    if old == new {
        return ToolOutput::error("old_string and new_string are the same");
    }
    let count = text.matches(old).count();
    if count == 0 {
        return ToolOutput::error(not_found_hint(&text, old, &shown));
    }
    if count > 1 && !replace_all {
        return ToolOutput::error(format!(
            "old_string appears {count} times in {shown}. Add surrounding lines to make it unique, or set replace_all."
        ));
    }
    let updated = if replace_all { text.replace(old, new) } else { text.replacen(old, new, 1) };
    if let Err(e) = tokio::fs::write(&path, &updated).await {
        return ToolOutput::error(format!("{shown}: {e}"));
    }
    let (removed, added) = (old.lines().count() * count.min(if replace_all { count } else { 1 }), new.lines().count() * if replace_all { count } else { 1 });
    ToolOutput::ok(format!("{shown} edited ({} replacement{})", if replace_all { count } else { 1 }, if replace_all && count > 1 { "s" } else { "" }), format!("{shown} +{added} −{removed}"))
}

/// Says why an edit did not match: weak models often fail on indentation or
/// paste the line numbers shown by read_file.
fn not_found_hint(text: &str, old: &str, shown: &str) -> String {
    let squash = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let numbered = old.lines().all(|l| {
        let trimmed = l.trim_start();
        trimmed.split_once('\t').map(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).unwrap_or(false)
    });
    if numbered {
        return format!("old_string was not found in {shown}: it contains the line numbers shown by read_file. Remove them.");
    }
    if squash(text).contains(&squash(old)) {
        return format!("old_string was not found in {shown}, but the same text exists with different spaces or line breaks. Copy the indentation exactly.");
    }
    format!("old_string was not found in {shown}. Read the file again and copy the text exactly.")
}

#[cfg(test)]
mod tests {
    use super::super::test_context;
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn read_numbers_lines_and_says_what_is_left() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        std::fs::write(ctx.cwd.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        let out = read_file(&ctx, &json!({"path": "a.txt", "offset": 2, "limit": 1})).await;
        assert!(out.ok);
        assert!(out.content.starts_with("     2\ttwo\n"));
        assert!(out.content.contains("lines 2 to 2 of 3"));
        assert!(!read_file(&ctx, &json!({"path": "missing.txt"})).await.ok);
    }

    #[tokio::test]
    async fn edit_needs_a_unique_match() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let file = ctx.cwd.join("a.rs");
        std::fs::write(&file, "let a = 1;\nlet b = 1;\n").unwrap();
        let twice = edit_file(&ctx, &json!({"path": "a.rs", "old_string": "= 1", "new_string": "= 2"})).await;
        assert!(!twice.ok && twice.content.contains("2 times"));
        let one = edit_file(&ctx, &json!({"path": "a.rs", "old_string": "let a = 1", "new_string": "let a = 5"})).await;
        assert!(one.ok, "{}", one.content);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "let a = 5;\nlet b = 1;\n");
        let all = edit_file(&ctx, &json!({"path": "a.rs", "old_string": "let", "new_string": "const", "replace_all": true})).await;
        assert!(all.ok);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "const a = 5;\nconst b = 1;\n");
    }

    #[tokio::test]
    async fn a_failed_edit_explains_itself() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        std::fs::write(ctx.cwd.join("a.py"), "def f():\n    return 1\n").unwrap();
        let spaces = edit_file(&ctx, &json!({"path": "a.py", "old_string": "def f():\n  return 1", "new_string": "x"})).await;
        assert!(spaces.content.contains("different spaces"));
        let numbers = edit_file(&ctx, &json!({"path": "a.py", "old_string": "     2\t    return 1", "new_string": "x"})).await;
        assert!(numbers.content.contains("line numbers"));
        assert_eq!(std::fs::read_to_string(ctx.cwd.join("a.py")).unwrap(), "def f():\n    return 1\n");
    }

    #[tokio::test]
    async fn write_creates_missing_folders() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let out = write_file(&ctx, &json!({"path": "deep/er/file.txt", "content": "hi\n"})).await;
        assert!(out.ok, "{}", out.content);
        assert_eq!(std::fs::read_to_string(ctx.cwd.join("deep/er/file.txt")).unwrap(), "hi\n");
        assert!(!write_file(&ctx, &json!({"path": "../x.txt", "content": "no"})).await.ok);
    }
}
