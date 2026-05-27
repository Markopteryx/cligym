use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use tempfile::TempDir;
use thiserror::Error;

use challenge::{Challenge, Fixture};

#[derive(Debug)]
pub struct Sandbox {
    tempdir: TempDir,
}

impl Sandbox {
    pub fn create(challenge: &Challenge) -> Result<Self, SandboxError> {
        Self::create_from_fixtures(&challenge.fixtures)
    }

    pub fn create_from_fixtures(fixtures: &[Fixture]) -> Result<Self, SandboxError> {
        let tempdir = tempfile::tempdir().map_err(SandboxError::CreateTempDir)?;
        for fixture in fixtures {
            materialize_fixture(tempdir.path(), fixture)?;
        }

        Ok(Self { tempdir })
    }

    pub fn path(&self) -> &Path {
        self.tempdir.path()
    }
}

#[derive(Debug, Error)]
pub enum SandboxError {
    #[error("failed to create sandbox tempdir")]
    CreateTempDir(#[source] io::Error),
    #[error("fixture path `{0}` is not safe inside the sandbox")]
    UnsafePath(String),
    #[error("failed to create fixture directory `{path}`")]
    CreateFixtureDirectory {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("failed to write fixture `{path}`")]
    WriteFixture {
        path: String,
        #[source]
        source: io::Error,
    },
}

fn materialize_fixture(root: &Path, fixture: &Fixture) -> Result<(), SandboxError> {
    let path = safe_fixture_path(root, &fixture.path)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| SandboxError::CreateFixtureDirectory {
            path: parent.display().to_string(),
            source,
        })?;
    }

    fs::write(&path, fixture.content.as_bytes()).map_err(|source| SandboxError::WriteFixture {
        path: path.display().to_string(),
        source,
    })
}

fn safe_fixture_path(root: &Path, fixture_path: &str) -> Result<PathBuf, SandboxError> {
    let relative = Path::new(fixture_path);
    if relative.as_os_str().is_empty() || relative.is_absolute() {
        return Err(SandboxError::UnsafePath(fixture_path.to_string()));
    }

    for component in relative.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(SandboxError::UnsafePath(fixture_path.to_string()));
            }
        }
    }

    Ok(root.join(relative))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use challenge::{Challenge, Fixture};
    use verify::VerifyConfig;

    use super::*;

    fn challenge_with_fixture(path: &str) -> Challenge {
        Challenge {
            id: "test".to_string(),
            title: "test".to_string(),
            difficulty: "easy".to_string(),
            prompt: "prompt".to_string(),
            fixtures: vec![Fixture {
                path: path.to_string(),
                content: "hello\n".to_string(),
            }],
            verify: VerifyConfig::OutputEquals {
                expected: "hello\n".to_string(),
            },
        }
    }

    #[test]
    fn materializes_nested_fixture() {
        let challenge = challenge_with_fixture("data/input.txt");
        let sandbox = Sandbox::create(&challenge).expect("sandbox created");

        let content =
            fs::read_to_string(sandbox.path().join("data/input.txt")).expect("fixture exists");
        assert_eq!(content, "hello\n");
    }

    #[test]
    fn rejects_parent_path_escape() {
        let challenge = challenge_with_fixture("../outside.txt");

        let error = Sandbox::create(&challenge).expect_err("path should be rejected");
        assert!(matches!(error, SandboxError::UnsafePath(_)));
    }
}
