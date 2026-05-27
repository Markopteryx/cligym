use anyhow::Context;

use challenge::{load_challenges, load_lessons};
use progress::ProgressStore;
use std::env::current_dir;
use tool_detection::{
    detect_tools, filter_challenges, filter_lessons, select_challenge_suites, startup_report,
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let project_root = current_dir().context("failed to determine current directory")?;
    let detection = detect_tools();
    let selection =
        select_challenge_suites(&detection).context("failed to select challenge suites")?;
    let startup_report = startup_report(&detection, &selection);
    let challenges =
        load_challenges(project_root.join("challenges")).context("failed to load challenges")?;
    let challenges = filter_challenges(challenges, &selection);
    let lessons = load_lessons(project_root.join("lessons")).context("failed to load lessons")?;
    let lessons = filter_lessons(lessons, &selection);
    let progress = ProgressStore::load_default().context("failed to load progress")?;

    tui::run(
        lessons,
        challenges,
        progress,
        detection.shell.non_interactive(),
        startup_report,
    )
    .await
}
