//! What a project declares about itself, in `.serge-code/project.toml`: how to
//! show it running, and what its follow-up page offers.

use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Project {
    pub preview: Option<Preview>,
    pub site: SitePage,
    /// The models this project wants for its roles, over the general ones.
    pub roles: crate::config::RoleOverrides,
}

/// How to see the application: where it answers, and which pages to follow.
#[derive(Debug, Clone, Deserialize)]
pub struct Preview {
    /// Command that starts the application, when Serge Code must start it.
    #[serde(default)]
    pub start: Option<String>,
    /// Address where the application answers.
    pub url: String,
    /// Pages to screenshot, as paths after the address.
    #[serde(default = "root_page")]
    pub pages: Vec<String>,
    /// Window widths: phone, tablet, desktop.
    #[serde(default = "usual_widths")]
    pub widths: Vec<u32>,
}

fn root_page() -> Vec<String> {
    vec!["/".into()]
}

fn usual_widths() -> Vec<u32> {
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
pub fn save_role(dir: &Path, role: &str, model: Option<String>, effort: Option<String>) -> anyhow::Result<()> {
    let file = dir.join(".serge-code/project.toml");
    let mut table: toml::Table = std::fs::read_to_string(&file).ok().and_then(|text| toml::from_str(&text).ok()).unwrap_or_default();
    let mut current: crate::config::RoleOverrides = table.get("roles").cloned().map(toml::Value::try_into).transpose()?.unwrap_or_default();
    let slot = current.slot(role).ok_or_else(|| anyhow::anyhow!("unknown_role: {role}"))?;
    crate::config::set_role(slot.get_or_insert_with(Default::default), role, model, effort);
    table.insert("roles".into(), toml::Value::try_from(&current)?);
    std::fs::create_dir_all(dir.join(".serge-code"))?;
    std::fs::write(&file, toml::to_string(&table)?)?;
    Ok(())
}

impl Project {
    pub fn load(dir: &Path) -> Self {
        std::fs::read_to_string(dir.join(".serge-code/project.toml")).ok().and_then(|text| toml::from_str(&text).ok()).unwrap_or_default()
    }

    /// The Markdown documents of the project, as paths relative to it.
    pub fn documents(&self, dir: &Path) -> Vec<PathBuf> {
        let sources: Vec<String> = if self.site.docs.is_empty() { vec!["README.md".into(), "docs".into()] } else { self.site.docs.clone() };
        let mut found = Vec::new();
        for source in sources {
            let path = dir.join(&source);
            if path.is_file() {
                found.push(PathBuf::from(source));
            } else if path.is_dir() {
                collect(&path, dir, &["md", "markdown", "txt"], 3, &mut found);
            }
        }
        found.truncate(300);
        found
    }

    pub fn mockups_dir(&self, dir: &Path) -> Option<PathBuf> {
        let names: Vec<String> = match &self.site.mockups {
            Some(name) => vec![name.clone()],
            None => vec!["maquettes".into(), "mockups".into()],
        };
        names.into_iter().map(|name| dir.join(name)).find(|path| path.is_dir())
    }

    /// The mock-ups: pages and images, relative to the project.
    pub fn mockups(&self, dir: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        if let Some(folder) = self.mockups_dir(dir) {
            collect(&folder, dir, &["html", "htm", "png", "jpg", "jpeg", "webp", "svg", "pdf"], 3, &mut found);
        }
        found.truncate(300);
        found
    }
}

fn collect(folder: &Path, base: &Path, extensions: &[&str], depth: usize, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            if depth > 0 {
                collect(&path, base, extensions, depth - 1, found);
            }
        } else if path.extension().and_then(|e| e.to_str()).map(|e| extensions.contains(&e.to_lowercase().as_str())).unwrap_or(false) {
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
        save_role(dir.path(), "lead", Some("mistral/mistral-5-flash".into()), Some("low".into())).unwrap();
        let again = Project::load(dir.path());
        assert_eq!(again.roles.lead.as_ref().unwrap().model, "mistral/mistral-5-flash");
        assert_eq!(again.preview.unwrap().pages.len(), 2);
        // No file: nothing declared, the defaults still apply.
        assert!(Project::load(&dir.path().join("docs")).preview.is_none());
    }
}
