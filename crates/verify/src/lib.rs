use std::{
    fmt::{self, Write},
    time::Duration,
};

use serde::Deserialize;
use similar::{ChangeTag, TextDiff};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub stdout: String,
    pub stderr: String,
    pub status: RunStatus,
    pub duration: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunStatus {
    Exited(Option<i32>),
    TimedOut,
    Cancelled,
}

impl RunStatus {
    pub fn is_success(&self) -> bool {
        matches!(self, Self::Exited(Some(0)))
    }
}

impl fmt::Display for RunStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exited(Some(code)) => write!(formatter, "exit {code}"),
            Self::Exited(None) => formatter.write_str("terminated by signal"),
            Self::TimedOut => formatter.write_str("timed out"),
            Self::Cancelled => formatter.write_str("cancelled"),
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VerifyConfig {
    OutputEquals { expected: String },
    Script { command: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationResult {
    pub passed: bool,
    pub message: String,
    pub expected: String,
    pub actual: String,
    pub diff: String,
}

#[derive(Debug, Error)]
pub enum VerifyError {
    #[error("script verifier is parsed but not implemented for the MVP: {command}")]
    UnsupportedScript { command: String },
}

pub fn verify_command_output(
    config: &VerifyConfig,
    output: &CommandOutput,
) -> Result<VerificationResult, VerifyError> {
    match config {
        VerifyConfig::OutputEquals { expected } => Ok(verify_output_equals(expected, output)),
        VerifyConfig::Script { command } => Err(VerifyError::UnsupportedScript {
            command: command.clone(),
        }),
    }
}

fn verify_output_equals(expected: &str, output: &CommandOutput) -> VerificationResult {
    let output_matches = output.stdout == expected;
    let passed = output.status.is_success() && output_matches;
    let message = if passed {
        "passed".to_string()
    } else if !output.status.is_success() {
        status_failure_message(&output.status)
    } else {
        "stdout did not match expected output".to_string()
    };

    VerificationResult {
        passed,
        message,
        expected: expected.to_string(),
        actual: output.stdout.clone(),
        diff: if output_matches {
            String::new()
        } else {
            unified_line_diff(expected, &output.stdout)
        },
    }
}

fn status_failure_message(status: &RunStatus) -> String {
    match status {
        RunStatus::Exited(Some(code)) => format!("command exited with status {code}"),
        RunStatus::Exited(None) => "command was terminated by signal".to_string(),
        RunStatus::TimedOut => "command timed out".to_string(),
        RunStatus::Cancelled => "command was cancelled".to_string(),
    }
}

fn unified_line_diff(expected: &str, actual: &str) -> String {
    let diff = TextDiff::from_lines(expected, actual);
    let mut output = String::new();

    for change in diff.iter_all_changes() {
        let prefix = match change.tag() {
            ChangeTag::Delete => "-",
            ChangeTag::Insert => "+",
            ChangeTag::Equal => " ",
        };
        let _ = write!(output, "{prefix}{change}");
    }

    output
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn command_output(stdout: &str, status: RunStatus) -> CommandOutput {
        CommandOutput {
            stdout: stdout.to_string(),
            stderr: String::new(),
            status,
            duration: Duration::from_millis(1),
        }
    }

    #[test]
    fn output_equals_passes_on_exact_stdout_and_zero_exit() {
        let output = command_output("hello\n", RunStatus::Exited(Some(0)));
        let result = verify_command_output(
            &VerifyConfig::OutputEquals {
                expected: "hello\n".to_string(),
            },
            &output,
        )
        .expect("verified");

        assert!(result.passed);
        assert!(result.diff.is_empty());
    }

    #[test]
    fn output_equals_fails_with_diff() {
        let output = command_output("hello cli\n", RunStatus::Exited(Some(0)));
        let result = verify_command_output(
            &VerifyConfig::OutputEquals {
                expected: "hello rust\n".to_string(),
            },
            &output,
        )
        .expect("verified");

        assert!(!result.passed);
        assert!(result.diff.contains("-hello rust"));
        assert!(result.diff.contains("+hello cli"));
    }

    #[test]
    fn script_verifier_is_unsupported_for_mvp() {
        let output = command_output("", RunStatus::Exited(Some(0)));
        let error = verify_command_output(
            &VerifyConfig::Script {
                command: "./verify.sh".to_string(),
            },
            &output,
        )
        .expect_err("script verifier is not implemented");

        assert!(matches!(error, VerifyError::UnsupportedScript { .. }));
    }
}
