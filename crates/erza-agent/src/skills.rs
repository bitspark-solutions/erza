//! Lightweight Markdown skill discovery (Hermes-style SKILL.md frontmatter).
//! Only metadata is indexed into prompts; bodies load on demand via `load_skill`.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct SkillMeta {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum SkillError {
    #[error("skill not found: {0}")]
    NotFound(String),
    #[error("I/O error reading skill: {0}")]
    Io(String),
}

/// Discover `<skills_dir>/*/SKILL.md` (one level) and parse `name:`/`description:`.
pub fn discover_skills(skills_dir: &Path) -> Vec<SkillMeta> {
    let Ok(entries) = std::fs::read_dir(skills_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let candidate = entry.path().join("SKILL.md");
        if candidate.is_file() {
            if let Some(meta) = parse_skill_file(&candidate) {
                out.push(meta);
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn parse_skill_file(path: &Path) -> Option<SkillMeta> {
    let text = std::fs::read_to_string(path).ok()?;
    let (mut name, mut description) = (None, None);
    let mut in_frontmatter = false;
    let mut seen_delim = 0;
    for line in text.lines() {
        let t = line.trim();
        if t == "---" {
            seen_delim += 1;
            in_frontmatter = seen_delim == 1;
            if seen_delim == 2 {
                break;
            }
            continue;
        }
        if !in_frontmatter {
            continue;
        }
        if let Some(v) = t.strip_prefix("name:") {
            name = Some(clean(v));
        } else if let Some(v) = t.strip_prefix("description:") {
            description = Some(clean(v));
        }
    }
    let fallback = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Some(SkillMeta {
        name: name.unwrap_or(fallback),
        description: description.unwrap_or_default(),
        path: path.to_path_buf(),
    })
}

fn clean(v: &str) -> String {
    v.trim().trim_matches('"').trim_matches('\'').to_string()
}

/// Load one skill's full body by name or directory name. On-demand only.
pub fn load_skill(skills_dir: &Path, name: &str) -> Result<String, SkillError> {
    for meta in discover_skills(skills_dir) {
        if meta.name == name
            || meta
                .path
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy() == name)
                .unwrap_or(false)
        {
            return std::fs::read_to_string(&meta.path).map_err(|e| SkillError::Io(e.to_string()));
        }
    }
    Err(SkillError::NotFound(name.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_and_loads_skill() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("erza-skills-test-{}-{nanos}", std::process::id()));
        let skill_dir = dir.join("code-review");
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: code-review\ndescription: \"Review code carefully\"\n---\n# Body\nDo the thing.\n",
        )
        .unwrap();
        let found = discover_skills(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "code-review");
        assert_eq!(found[0].description, "Review code carefully");
        let body = load_skill(&dir, "code-review").unwrap();
        assert!(body.contains("Do the thing."));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
