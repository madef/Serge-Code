//! Skills: packaged instructions a model loads when a task calls for them.
//! The format is the open Agent Skills format that Claude uses: a folder
//! with a `SKILL.md` whose front matter gives a name and a description.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// The instructions, without the front matter.
    pub body: String,
    /// The folder of the skill, with its scripts and references. None for a
    /// skill shipped inside the program.
    pub dir: Option<PathBuf>,
    /// Where it comes from: "project", "user" or "built-in".
    pub origin: &'static str,
    /// Listed to the models, which may load it by themselves.
    pub model_invocable: bool,
    /// Can be started by the user with `/name`.
    pub user_invocable: bool,
}

/// Skills shipped inside the program: each a folder name and its files.
const BUILT_IN: &[(&str, &[(&str, &str)])] = &[
    ("review-diff", &[("SKILL.md", include_str!("../skills/review-diff/SKILL.md"))]),
    ("write-tests", &[("SKILL.md", include_str!("../skills/write-tests/SKILL.md"))]),
    ("fix-failing-tests", &[("SKILL.md", include_str!("../skills/fix-failing-tests/SKILL.md"))]),
    ("commit", &[("SKILL.md", include_str!("../skills/commit/SKILL.md"))]),
    ("explain-code", &[("SKILL.md", include_str!("../skills/explain-code/SKILL.md"))]),
    ("merge-request", &[("SKILL.md", include_str!("../skills/merge-request/SKILL.md"))]),
    (
        "browser-check",
        &[("SKILL.md", include_str!("../skills/browser-check/SKILL.md")), ("scripts/layout.js", include_str!("../skills/browser-check/scripts/layout.js"))],
    ),
];

/// Writes a built-in skill to disk when it has files besides its
/// instructions, so that a model can read and run them. Returns its folder.
fn unpack(data_dir: &Path, name: &str, files: &[(&str, &str)]) -> Option<PathBuf> {
    if files.len() < 2 {
        return None;
    }
    let folder = data_dir.join("skills").join(name);
    for (path, content) in files {
        let target = folder.join(path);
        if std::fs::read_to_string(&target).map(|existing| existing == *content).unwrap_or(false) {
            continue;
        }
        std::fs::create_dir_all(target.parent()?).ok()?;
        std::fs::write(&target, content).ok()?;
    }
    folder.canonicalize().ok()
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    let quoted = value.len() >= 2 && ((value.starts_with('"') && value.ends_with('"')) || (value.starts_with('\'') && value.ends_with('\'')));
    if quoted {
        value[1..value.len() - 1].replace("\\\"", "\"").replace("''", "'")
    } else {
        value.to_string()
    }
}

/// Reads the front matter of a SKILL.md: top-level `key: value` pairs, with
/// YAML block scalars (`>` and `|`) for long values. Nested structures are
/// kept as raw text; nothing here needs them.
fn front_matter(text: &str) -> (BTreeMap<String, String>, &str) {
    let mut fields = BTreeMap::new();
    let text = text.trim_start_matches('\u{feff}');
    let Some(rest) = text.strip_prefix("---") else {
        return (fields, text);
    };
    let Some(end) = rest.find("\n---") else {
        return (fields, text);
    };
    let (header, body) = (&rest[..end], &rest[end + 4..]);
    let body = body.strip_prefix('\r').unwrap_or(body);
    let body = body.strip_prefix('\n').unwrap_or(body);
    let lines: Vec<&str> = header.lines().collect();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        index += 1;
        if line.trim().is_empty() || line.starts_with(' ') || line.starts_with('\t') || line.trim_start().starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        let block = value.is_empty() || value.starts_with('>') || value.starts_with('|');
        if !block {
            fields.insert(key.trim().to_string(), unquote(value));
            continue;
        }
        let mut parts: Vec<&str> = Vec::new();
        while index < lines.len() && (lines[index].starts_with(' ') || lines[index].starts_with('\t') || lines[index].trim().is_empty()) {
            parts.push(lines[index].trim());
            index += 1;
        }
        let joined = if value.starts_with('|') { parts.join("\n") } else { parts.join(" ") };
        fields.insert(key.trim().to_string(), joined.trim().to_string());
    }
    (fields, body)
}

fn truthy(fields: &BTreeMap<String, String>, key: &str, default: bool) -> bool {
    match fields.get(key).map(|v| v.to_lowercase()) {
        Some(value) if value == "true" || value == "yes" => true,
        Some(value) if value == "false" || value == "no" => false,
        _ => default,
    }
}

/// Reads one SKILL.md. The folder name is used when the front matter has no name.
pub fn parse(text: &str, folder: Option<&Path>, origin: &'static str) -> Option<Skill> {
    let (fields, body) = front_matter(text);
    let folder_name = folder.and_then(|f| f.file_name()).and_then(|n| n.to_str()).map(str::to_string);
    let name = fields.get("name").cloned().filter(|n| !n.is_empty()).or(folder_name)?;
    let valid = !name.is_empty() && name.len() <= 64 && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !valid {
        return None;
    }
    // Without a description no model can know when to use it; the first
    // paragraph of the body stands in.
    let description = fields.get("description").cloned().filter(|d| !d.is_empty()).or_else(|| {
        body.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_string)
    })?;
    Some(Skill {
        name,
        description,
        body: body.trim().to_string(),
        dir: folder.map(Path::to_path_buf),
        origin,
        model_invocable: !truthy(&fields, "disable-model-invocation", false),
        user_invocable: truthy(&fields, "user-invocable", true),
    })
}

fn scan(dir: &Path, origin: &'static str, found: &mut Vec<Skill>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut folders: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    folders.sort();
    for folder in folders {
        let Ok(text) = std::fs::read_to_string(folder.join("SKILL.md")) else {
            continue;
        };
        let folder = folder.canonicalize().unwrap_or(folder);
        match parse(&text, Some(&folder), origin) {
            Some(skill) if !found.iter().any(|s| s.name == skill.name) => found.push(skill),
            Some(_) => {}
            None => tracing::warn!("skill left aside, no valid name or description: {}", folder.display()),
        }
    }
}

/// Every skill a session can use. A project's skills win over the user's,
/// which win over the built-in ones. Claude's folders are read as they are.
pub fn discover(cwd: &Path, config_dir: &Path, data_dir: &Path) -> Vec<Skill> {
    let mut found = Vec::new();
    scan(&cwd.join(".serge-code/skills"), "project", &mut found);
    scan(&cwd.join(".claude/skills"), "project", &mut found);
    scan(&config_dir.join("skills"), "user", &mut found);
    if let Some(home) = dirs::home_dir() {
        scan(&home.join(".claude/skills"), "user", &mut found);
    }
    for (name, files) in BUILT_IN {
        if found.iter().any(|s| s.name == *name) {
            continue;
        }
        let folder = unpack(data_dir, name, files);
        if let Some(skill) = parse(files[0].1, folder.as_deref(), "built-in") {
            found.push(skill);
        }
    }
    found
}

/// The list given to a model at the start: names and descriptions only. The
/// instructions are loaded when a skill is used.
pub fn listing(skills: &[Skill]) -> String {
    skills
        .iter()
        .filter(|s| s.model_invocable)
        .map(|s| {
            let description: String = s.description.chars().take(400).collect();
            format!("- {}: {description}", s.name)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn files_of(dir: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.file_name().map(|n| n != "SKILL.md").unwrap_or(false) {
                if let Ok(relative) = path.strip_prefix(dir) {
                    files.push(relative.display().to_string());
                }
            }
        }
    }
    files.sort();
    files.truncate(100);
    files
}

/// The instructions of a skill as a model receives them.
pub fn load(skill: &Skill) -> String {
    let mut text = format!("Skill \"{}\". Follow these instructions.\n\n{}", skill.name, skill.body);
    if let Some(dir) = &skill.dir {
        let files = files_of(dir);
        if !files.is_empty() {
            text.push_str(&format!(
                "\n\nThis skill's folder is {}. Its files, to read or run only when the instructions call for them:\n{}",
                dir.display(),
                files.iter().map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n")
            ));
        }
    }
    text
}

/// A message that starts with `/name` starts that skill: the instructions
/// are put in front of what the user wrote after the name.
pub fn expand(skills: &[Skill], message: &str) -> Option<String> {
    let rest = message.trim_start().strip_prefix('/')?;
    let (name, arguments) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let name = if name == "mr" || name == "pr" { "merge-request" } else { name };
    let skill = skills.iter().find(|s| s.name == name && s.user_invocable)?;
    let arguments = arguments.trim();
    let request = if arguments.is_empty() { "Do it now.".to_string() } else { format!("The user's request: {arguments}") };
    Some(format!("{}\n\n{request}", load(skill)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_front_matter_is_read() {
        let text = "---\nname: deploy-site\ndescription: >-\n  Deploy the site to production.\n  Use when asked to ship.\nallowed-tools: Bash(git *)\ndisable-model-invocation: true\nmetadata:\n  author: me\n---\n\n# Deploy\n\nRun `make deploy`.\n";
        let skill = parse(text, None, "user").unwrap();
        assert_eq!(skill.name, "deploy-site");
        assert_eq!(skill.description, "Deploy the site to production. Use when asked to ship.");
        assert_eq!(skill.body, "# Deploy\n\nRun `make deploy`.");
        assert!(!skill.model_invocable && skill.user_invocable);
    }

    #[test]
    fn the_folder_gives_the_name_when_the_file_has_none() {
        let skill = parse("---\ndescription: \"Says: hello\"\n---\nBody", Some(Path::new("/x/say-hello")), "user").unwrap();
        assert_eq!((skill.name.as_str(), skill.description.as_str()), ("say-hello", "Says: hello"));
        assert!(parse("---\nname: Bad Name\ndescription: d\n---\n", None, "user").is_none());
        assert!(parse("no front matter and no folder", None, "user").is_none());
    }

    #[test]
    fn built_in_skills_are_all_valid() {
        let dir = tempfile::tempdir().unwrap();
        let skills = discover(dir.path(), dir.path(), dir.path());
        for name in ["review-diff", "write-tests", "fix-failing-tests", "commit", "explain-code", "browser-check"] {
            let skill = skills.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("{name} is missing"));
            assert!(skill.description.len() > 40 && skill.body.len() > 200);
        }
        // A built-in skill with a script is unpacked, so that the script can be run.
        let browser = skills.iter().find(|s| s.name == "browser-check").unwrap();
        assert!(browser.dir.as_ref().unwrap().join("scripts/layout.js").is_file());
        assert!(load(browser).contains("- scripts/layout.js"));
    }

    #[test]
    fn a_project_skill_wins_and_lists_its_files() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join(".claude/skills/commit");
        std::fs::create_dir_all(folder.join("scripts")).unwrap();
        std::fs::write(folder.join("SKILL.md"), "---\nname: commit\ndescription: Our way to commit.\n---\nUse scripts/check.sh first.").unwrap();
        std::fs::write(folder.join("scripts/check.sh"), "#!/bin/sh\n").unwrap();
        let skills = discover(dir.path(), &dir.path().join("config"), &dir.path().join("data"));
        let commit = skills.iter().find(|s| s.name == "commit").unwrap();
        assert_eq!(commit.origin, "project");
        assert!(load(commit).contains("- scripts/check.sh"));
        assert!(listing(&skills).contains("- commit: Our way to commit."));
        let started = expand(&skills, "/commit only the docs").unwrap();
        assert!(started.contains("Use scripts/check.sh first.") && started.ends_with("The user's request: only the docs"));
        assert!(expand(&skills, "/unknown thing").is_none());
        assert!(expand(&skills, "commit please").is_none());
    }
}
