use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};
use serde::Deserialize;

use verify::VerifyConfig;

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct Challenge {
    pub id: String,
    pub title: String,
    pub difficulty: String,
    pub prompt: String,
    #[serde(default)]
    pub fixtures: Vec<Fixture>,
    pub verify: VerifyConfig,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct Fixture {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone)]
pub struct LoadedChallenge {
    pub tool: String,
    pub path: PathBuf,
    pub challenge: Challenge,
}

pub fn load_challenges(root: impl AsRef<Path>) -> Result<Vec<LoadedChallenge>> {
    let root = root.as_ref();
    if !root.exists() {
        return Ok(Vec::new());
    }

    let mut challenges = Vec::new();
    visit_challenge_dir(root, root, &mut challenges)?;
    challenges.sort_by(|a, b| {
        a.tool
            .cmp(&b.tool)
            .then_with(|| a.challenge.id.cmp(&b.challenge.id))
            .then_with(|| a.path.cmp(&b.path))
    });

    Ok(challenges)
}

fn visit_challenge_dir(
    root: &Path,
    dir: &Path,
    challenges: &mut Vec<LoadedChallenge>,
) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("failed to read {}", dir.display()))? {
        let entry = entry.with_context(|| format!("failed to read entry in {}", dir.display()))?;
        let path = entry.path();

        if path.is_dir() {
            visit_challenge_dir(root, &path, challenges)?;
        } else if path
            .extension()
            .is_some_and(|extension| extension == "toml")
        {
            challenges.push(load_challenge_file(root, &path)?);
        }
    }

    Ok(())
}

fn load_challenge_file(root: &Path, path: &Path) -> Result<LoadedChallenge> {
    let source = fs::read_to_string(path)
        .with_context(|| format!("failed to read challenge {}", path.display()))?;
    let challenge: Challenge = toml::from_str(&source)
        .with_context(|| format!("failed to parse challenge {}", path.display()))?;
    let tool = tool_name(root, path)?;

    Ok(LoadedChallenge {
        tool,
        path: path.to_path_buf(),
        challenge,
    })
}

fn tool_name(root: &Path, path: &Path) -> Result<String> {
    let relative = path
        .strip_prefix(root)
        .with_context(|| format!("{} is not below {}", path.display(), root.display()))?;
    let tool = relative
        .components()
        .next()
        .ok_or_else(|| anyhow!("challenge file {} has no tool directory", path.display()))?;

    Ok(tool.as_os_str().to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use verify::VerifyConfig;

    #[test]
    fn parses_output_equals_challenge() {
        let challenge: Challenge = toml::from_str(
            r#"
id = "awk-001"
title = "Second column"
difficulty = "easy"
prompt = "Print the second column."

[[fixtures]]
path = "people.txt"
content = "alice 10\nbob 20\n"

[verify]
kind = "output_equals"
expected = "10\n20\n"
"#,
        )
        .expect("challenge parses");

        assert_eq!(challenge.id, "awk-001");
        assert_eq!(challenge.fixtures[0].path, "people.txt");
        assert_eq!(
            challenge.verify,
            VerifyConfig::OutputEquals {
                expected: "10\n20\n".to_string()
            }
        );
    }

    #[test]
    fn parses_script_verifier_stub() {
        let challenge: Challenge = toml::from_str(
            r#"
id = "script-001"
title = "Script"
difficulty = "easy"
prompt = "Run something."

[verify]
kind = "script"
command = "./verify.sh"
"#,
        )
        .expect("challenge parses");

        assert_eq!(
            challenge.verify,
            VerifyConfig::Script {
                command: "./verify.sh".to_string()
            }
        );
    }

    #[test]
    fn bundled_challenges_are_ls_eza_grep_and_rg() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../challenges");
        let challenges = load_challenges(root).expect("bundled challenges load");
        let tools = challenges
            .iter()
            .map(|loaded| loaded.tool.as_str())
            .collect::<std::collections::BTreeSet<_>>();

        assert_eq!(challenges.len(), 12);
        assert_eq!(
            tools,
            std::collections::BTreeSet::from(["eza", "grep", "ls", "rg"])
        );
        assert!(
            challenges
                .iter()
                .any(|loaded| loaded.challenge.difficulty == "easy")
        );
        assert!(
            challenges
                .iter()
                .any(|loaded| loaded.challenge.difficulty == "medium")
        );
        assert!(
            challenges
                .iter()
                .any(|loaded| loaded.challenge.difficulty == "hard")
        );
    }
}
