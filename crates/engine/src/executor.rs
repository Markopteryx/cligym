use std::{
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use tokio::{process::Command, sync::oneshot, time::sleep};
use tool_detection::ShellConfig;
pub use verify::{CommandOutput, RunStatus};

pub async fn run_shell_command(
    command: &str,
    cwd: &Path,
    shell: &ShellConfig,
    limit: Duration,
    cancel: Option<oneshot::Receiver<()>>,
) -> Result<CommandOutput> {
    let mut child = Command::new(&shell.program);
    let args = shell.command_args(command);
    child
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let child = child
        .spawn()
        .with_context(|| format!("failed to spawn shell command `{command}`"))?;
    let started = Instant::now();

    if let Some(cancel) = cancel {
        let wait = child.wait_with_output();
        tokio::pin!(wait);

        tokio::select! {
            output = &mut wait => output_to_command_output(output.context("failed to wait for command")?, started),
            _ = sleep(limit) => Ok(interrupted_output(RunStatus::TimedOut, started)),
            _ = cancel => Ok(interrupted_output(RunStatus::Cancelled, started)),
        }
    } else {
        let wait = child.wait_with_output();
        tokio::pin!(wait);

        tokio::select! {
            output = &mut wait => output_to_command_output(output.context("failed to wait for command")?, started),
            _ = sleep(limit) => Ok(interrupted_output(RunStatus::TimedOut, started)),
        }
    }
}

fn output_to_command_output(
    output: std::process::Output,
    started: Instant,
) -> Result<CommandOutput> {
    Ok(CommandOutput {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        status: RunStatus::Exited(output.status.code()),
        duration: started.elapsed(),
    })
}

fn interrupted_output(status: RunStatus, started: Instant) -> CommandOutput {
    CommandOutput {
        stdout: String::new(),
        stderr: String::new(),
        status,
        duration: started.elapsed(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tempfile::tempdir;
    use tool_detection::ShellConfig;

    use super::*;

    fn plain_sh() -> ShellConfig {
        ShellConfig {
            program: "sh".to_string(),
            interactive: false,
        }
    }

    #[tokio::test]
    async fn captures_stdout_and_exit_status() {
        let cwd = tempdir().expect("tempdir");
        let output = run_shell_command(
            "printf hello",
            cwd.path(),
            &plain_sh(),
            Duration::from_secs(1),
            None,
        )
        .await
        .expect("command runs");

        assert_eq!(output.stdout, "hello");
        assert_eq!(output.stderr, "");
        assert_eq!(output.status, RunStatus::Exited(Some(0)));
    }

    #[tokio::test]
    async fn command_uses_requested_cwd() {
        let cwd = tempdir().expect("tempdir");
        std::fs::write(cwd.path().join("input.txt"), "from fixture").expect("fixture");

        let output = run_shell_command(
            "cat input.txt",
            cwd.path(),
            &plain_sh(),
            Duration::from_secs(1),
            None,
        )
        .await
        .expect("command runs");

        assert_eq!(output.stdout, "from fixture");
    }

    #[tokio::test]
    async fn times_out_slow_command() {
        let cwd = tempdir().expect("tempdir");
        let output = run_shell_command(
            "sleep 2",
            cwd.path(),
            &plain_sh(),
            Duration::from_millis(50),
            None,
        )
        .await
        .expect("command runs");

        assert_eq!(output.status, RunStatus::TimedOut);
    }
}
