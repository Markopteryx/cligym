use std::{collections::BTreeSet, fs, path::PathBuf};

use anyhow::{Context, Result};
use directories::ProjectDirs;
use rusqlite::{Connection, params};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Progress {
    pub passed: BTreeSet<String>,
    pub completed_lessons: BTreeSet<String>,
}

#[derive(Debug)]
pub struct ProgressStore {
    connection: Connection,
    progress: Progress,
}

impl ProgressStore {
    pub fn load_default() -> Result<Self> {
        let project_dirs = ProjectDirs::from("dev", "cligym", "cligym")
            .context("could not determine platform config directory")?;
        Self::load(project_dirs.config_dir().join("progress.sqlite"))
    }

    pub fn load(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("failed to create progress directory {}", parent.display())
            })?;
        }

        let connection = Connection::open(&path)
            .with_context(|| format!("failed to open progress database {}", path.display()))?;
        migrate(&connection).context("failed to migrate progress database")?;
        let progress = load_progress(&connection).context("failed to load progress database")?;

        Ok(Self {
            connection,
            progress,
        })
    }

    pub fn mark_passed(&mut self, challenge_id: impl Into<String>) -> Result<()> {
        let challenge_id = challenge_id.into();
        self.connection
            .execute(
                "INSERT OR IGNORE INTO practice_progress (challenge_id) VALUES (?1)",
                params![challenge_id],
            )
            .context("failed to save practice progress")?;
        self.progress.passed.insert(challenge_id);
        Ok(())
    }

    pub fn mark_lesson_completed(&mut self, lesson_id: impl Into<String>) -> Result<()> {
        let lesson_id = lesson_id.into();
        self.connection
            .execute(
                "INSERT OR IGNORE INTO lesson_progress (lesson_id) VALUES (?1)",
                params![lesson_id],
            )
            .context("failed to save lesson progress")?;
        self.progress.completed_lessons.insert(lesson_id);
        Ok(())
    }

    pub fn is_passed(&self, challenge_id: &str) -> bool {
        self.progress.passed.contains(challenge_id)
    }

    pub fn is_lesson_completed(&self, lesson_id: &str) -> bool {
        self.progress.completed_lessons.contains(lesson_id)
    }
}

fn migrate(connection: &Connection) -> Result<()> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS practice_progress (
            challenge_id TEXT PRIMARY KEY NOT NULL,
            passed_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );

        CREATE TABLE IF NOT EXISTS lesson_progress (
            lesson_id TEXT PRIMARY KEY NOT NULL,
            completed_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );
        ",
    )?;

    Ok(())
}

fn load_progress(connection: &Connection) -> Result<Progress> {
    Ok(Progress {
        passed: load_id_set(connection, "SELECT challenge_id FROM practice_progress")?,
        completed_lessons: load_id_set(connection, "SELECT lesson_id FROM lesson_progress")?,
    })
}

fn load_id_set(connection: &Connection, query: &str) -> Result<BTreeSet<String>> {
    let mut statement = connection.prepare(query)?;
    let ids = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<std::result::Result<BTreeSet<_>, _>>()?;

    Ok(ids)
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn saves_and_loads_practice_progress() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("progress.sqlite");

        let mut store = ProgressStore::load(&path).expect("progress loads");
        store.mark_passed("awk-001").expect("progress saves");

        let loaded = ProgressStore::load(&path).expect("progress reloads");
        assert!(loaded.is_passed("awk-001"));
    }

    #[test]
    fn saves_and_loads_lesson_progress() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("progress.sqlite");

        let mut store = ProgressStore::load(&path).expect("progress loads");
        store
            .mark_lesson_completed("ls-001")
            .expect("lesson progress saves");

        let loaded = ProgressStore::load(&path).expect("progress reloads");
        assert!(loaded.is_lesson_completed("ls-001"));
    }
}
