pub mod executor;

use std::time::Duration;

use challenge::{Challenge, Fixture};
use sandbox::Sandbox;
use tokio::sync::oneshot;
use tool_detection::ShellConfig;
use verify::{self, VerificationResult};

pub use executor::CommandOutput;

pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub struct ChallengeRunResult {
    pub command: executor::CommandOutput,
    pub verification: VerificationResult,
}

pub async fn run_challenge(
    challenge: &Challenge,
    command: &str,
    shell: &ShellConfig,
    cancel: Option<oneshot::Receiver<()>>,
) -> anyhow::Result<ChallengeRunResult> {
    let sandbox = Sandbox::create(challenge)?;
    let command =
        executor::run_shell_command(command, sandbox.path(), shell, COMMAND_TIMEOUT, cancel)
            .await?;
    let verification = verify::verify_command_output(&challenge.verify, &command)?;

    Ok(ChallengeRunResult {
        command,
        verification,
    })
}

pub async fn run_lesson(
    fixtures: &[Fixture],
    command: &str,
    shell: &ShellConfig,
    cancel: Option<oneshot::Receiver<()>>,
) -> anyhow::Result<CommandOutput> {
    let sandbox = Sandbox::create_from_fixtures(fixtures)?;
    executor::run_shell_command(command, sandbox.path(), shell, COMMAND_TIMEOUT, cancel).await
}
