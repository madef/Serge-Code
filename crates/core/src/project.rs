//! What a project declares about itself, in `.serge-code/project.toml`: how to
//! show it running, and what its follow-up page offers.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Project {
    pub preview: Option<Preview>,
    pub site: SitePage,
    /// The models this project wants for its roles, over the general ones.
    pub roles: crate::config::RoleOverrides,
    pub tests: Tests,
}

/// How the whole of the project is tested: what `/test` runs, without a model.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Tests {
    /// Shell commands run from the project's folder, in order: formatter,
    /// linter, unit tests, end-to-end tests.
    pub commands: Vec<String>,
}

/// How to see the application: where it answers, and which pages to follow.
/// Written here by hand, it wins over what Serge Code finds or was told
/// (see `preview`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Preview {
    /// Command that starts the application, when Serge Code must start it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    /// Address where the application answers.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// A folder of plain pages, relative to the project ("." for the project
    /// itself): Serge Code serves it itself, nothing has to be started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub serve: Option<String>,
    /// Pages to screenshot, as paths after the address.
    #[serde(default = "root_page")]
    pub pages: Vec<String>,
    /// Window widths: phone, tablet, desktop.
    #[serde(default = "usual_widths")]
    pub widths: Vec<u32>,
    /// What a screenshot holds: the whole page from top to bottom (the
    /// default), or `"screen"`, only what a window shows. For pages whose
    /// scroll drives an animation: photographed whole, they are very tall
    /// and show nothing of what a visitor sees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<String>,
}

impl Preview {
    /// Whether a screenshot is what a window shows, not the whole page.
    pub fn screen(&self) -> bool {
        self.frame.as_deref() == Some("screen")
    }
}

pub(crate) fn root_page() -> Vec<String> {
    vec!["/".into()]
}

pub(crate) fn usual_widths() -> Vec<u32> {
    vec![390, 768, 1440]
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SitePage {
    /// Markdown files and folders shown as documents. Default: README.md and docs/.
    pub docs: Vec<String>,
    /// Folder of mock-ups: HTML pages and images. Default: maquettes/ or mockups/.
    pub mockups: Option<String>,
    pub links: Vec<Link>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Link {
    pub title: String,
    pub url: String,
}

/// Records the model or the effort of a role in the project's own file,
/// leaving everything else in it untouched.
pub fn save_role(dir: &Path, role: &str, model: Option<String>, effort: Option<String>, mode: Option<String>) -> anyhow::Result<()> {
    let file = dir.join(".serge-code/project.toml");
    // A file that cannot be understood holds other settings: it is not written over.
    let mut table: toml::Table = match std::fs::read_to_string(&file) {
        Ok(text) => toml::from_str(&text).map_err(|error| anyhow::anyhow!("{} cannot be understood: {error}", file.display()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
        Err(error) => return Err(anyhow::anyhow!("cannot read {}: {error}", file.display())),
    };
    let mut current: crate::config::RoleOverrides = table.get("roles").cloned().map(toml::Value::try_into).transpose()?.unwrap_or_default();
    let slot = current.slot(role).ok_or_else(|| anyhow::anyhow!("unknown_role: {role}"))?;
    crate::config::set_role(slot.get_or_insert_with(Default::default), role, model, effort, mode);
    table.insert("roles".into(), toml::Value::try_from(&current)?);
    crate::config::write_whole(&file, toml::to_string(&table)?.as_bytes(), false)
}

impl Project {
    pub fn load(dir: &Path) -> Self {
        std::fs::read_to_string(dir.join(".serge-code/project.toml")).ok().and_then(|text| toml::from_str(&text).ok()).unwrap_or_default()
    }

    /// The Markdown documents of the project, as paths relative to it. What
    /// the project's file names is only followed inside the project.
    pub fn documents(&self, dir: &Path) -> Vec<PathBuf> {
        const KINDS: [&str; 3] = ["md", "markdown", "txt"];
        let sources: Vec<String> = if self.site.docs.is_empty() { vec!["README.md".into(), "docs".into()] } else { self.site.docs.clone() };
        let mut found = Vec::new();
        let Ok(base) = dir.canonicalize() else {
            return found;
        };
        for source in sources {
            let Some(path) = inside(&base, &base.join(&source)) else {
                continue;
            };
            if path.is_file() {
                if has_kind(&path, &KINDS) {
                    found.extend(path.strip_prefix(&base).map(Path::to_path_buf));
                }
            } else if path.is_dir() {
                collect(&path, &base, &KINDS, 3, &mut found);
            }
        }
        found.truncate(300);
        found
    }

    /// The folder of the mock-ups, at its real place inside the project.
    pub fn mockups_dir(&self, dir: &Path) -> Option<PathBuf> {
        let names: Vec<String> = match &self.site.mockups {
            Some(name) => vec![name.clone()],
            None => vec!["maquettes".into(), "mockups".into()],
        };
        let base = dir.canonicalize().ok()?;
        names.into_iter().filter_map(|name| inside(&base, &base.join(name))).find(|path| path.is_dir())
    }

    /// The mock-ups: pages and images, relative to the project.
    pub fn mockups(&self, dir: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        if let (Some(folder), Ok(base)) = (self.mockups_dir(dir), dir.canonicalize()) {
            collect(&folder, &base, &["html", "htm", "png", "jpg", "jpeg", "webp", "svg", "pdf"], 3, &mut found);
        }
        found.truncate(300);
        found
    }
}

/// The real place of `path` when it is inside `base` (itself a real path):
/// neither a path written in the project's file nor a link found in the
/// project leads the site anywhere else.
pub fn inside(base: &Path, path: &Path) -> Option<PathBuf> {
    let path = path.canonicalize().ok()?;
    path.starts_with(base).then_some(path)
}

fn has_kind(path: &Path, extensions: &[&str]) -> bool {
    path.extension().and_then(|e| e.to_str()).map(|e| extensions.contains(&e.to_lowercase().as_str())).unwrap_or(false)
}

pub(crate) fn collect(folder: &Path, base: &Path, extensions: &[&str], depth: usize, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        // Links are not followed: what is listed is in the project for real.
        let link = path.symlink_metadata().map(|m| m.file_type().is_symlink()).unwrap_or(true);
        if name.starts_with('.') || link {
            continue;
        }
        if path.is_dir() {
            if depth > 0 {
                collect(&path, base, extensions, depth - 1, found);
            }
        } else if has_kind(&path, extensions) {
            if let Ok(relative) = path.strip_prefix(base) {
                found.push(relative.to_path_buf());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_declares_its_preview_and_its_page() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".serge-code")).unwrap();
        std::fs::create_dir_all(dir.path().join("docs/deep")).unwrap();
        std::fs::create_dir_all(dir.path().join("maquettes")).unwrap();
        std::fs::write(dir.path().join(".serge-code/project.toml"), "[preview]\nurl = \"http://127.0.0.1:8000\"\npages = [\"/\", \"/contact\"]\n\n[[site.links]]\ntitle = \"Guide\"\nurl = \"https://example.org\"\n").unwrap();
        for file in ["README.md", "docs/a.md", "docs/deep/b.md", "docs/skip.png", "maquettes/home.html", "maquettes/logo.png"] {
            std::fs::write(dir.path().join(file), "x").unwrap();
        }
        let project = Project::load(dir.path());
        let preview = project.preview.clone().unwrap();
        assert_eq!((preview.pages.len(), preview.widths.clone()), (2, vec![390, 768, 1440]));
        assert_eq!(project.documents(dir.path()), [PathBuf::from("README.md"), PathBuf::from("docs/a.md"), PathBuf::from("docs/deep/b.md")]);
        assert_eq!(project.mockups(dir.path()), [PathBuf::from("maquettes/home.html"), PathBuf::from("maquettes/logo.png")]);
        assert_eq!(project.site.links[0].title, "Guide");
        // A role is recorded without losing what the file already says.
        save_role(dir.path(), "lead", Some("mistral/mistral-5-flash".into()), Some("low".into()), None).unwrap();
        let again = Project::load(dir.path());
        assert_eq!(again.roles.lead.as_ref().unwrap().model, "mistral/mistral-5-flash");
        assert_eq!(again.preview.unwrap().pages.len(), 2);
        // No file: nothing declared, the defaults still apply.
        assert!(Project::load(&dir.path().join("docs")).preview.is_none());
    }
}
