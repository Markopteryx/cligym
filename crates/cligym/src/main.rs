use anyhow::Context;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let project_root = std::env::current_dir().context("failed to determine current directory")?;
    let detection = tool_detection::detect_tools();
    let selection = tool_detection::select_challenge_suites(&detection)
        .context("failed to select challenge suites")?;
    let startup_report = tool_detection::startup_report(&detection, &selection);
    let challenges = challenge::load_challenges(project_root.join("challenges"))
        .context("failed to load challenges")?;
    let challenges = tool_detection::filter_challenges(challenges, &selection);
    let progress = progress::ProgressStore::load_default().context("failed to load progress")?;

    tui::run(challenges, progress, detection.shell, startup_report).await
}
