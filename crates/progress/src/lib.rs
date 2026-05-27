use std::{collections::BTreeSet, fs, io, path::PathBuf};

use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Progress {
    #[serde(default)]
    pub passed: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub struct ProgressStore {
    path: PathBuf,
    progress: Progress,
}

impl ProgressStore {
    pub fn load_default() -> Result<Self> {
        let project_dirs = ProjectDirs::from("dev", "cligym", "cligym")
            .context("could not determine platform config directory")?;
        Self::load(project_dirs.config_dir().join("progress.json"))
    }

    pub fn load(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let progress = match fs::read_to_string(&path) {
            Ok(source) => serde_json::from_str(&source)
                .with_context(|| format!("failed to parse progress file {}", path.display()))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Progress::default(),
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to read progress file {}", path.display()));
            }
        };

        Ok(Self { path, progress })
    }

    pub fn save(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("failed to create progress directory {}", parent.display())
            })?;
        }

        let source =
            serde_json::to_string_pretty(&self.progress).context("failed to serialize progress")?;
        fs::write(&self.path, source)
            .with_context(|| format!("failed to write progress file {}", self.path.display()))
    }

    pub fn mark_passed(&mut self, challenge_id: impl Into<String>) {
        self.progress.passed.insert(challenge_id.into());
    }

    pub fn is_passed(&self, challenge_id: &str) -> bool {
        self.progress.passed.contains(challenge_id)
    }

    #[cfg(test)]
    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn saves_and_loads_progress() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("progress.json");

        let mut store = ProgressStore::load(&path).expect("progress loads");
        store.mark_passed("awk-001");
        store.save().expect("progress saves");

        let loaded = ProgressStore::load(store.path()).expect("progress reloads");
        assert!(loaded.is_passed("awk-001"));
    }
}
