use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    io::{self, Write},
    path::Path,
    process::Command,
};

use anyhow::Result;

use challenge::{LoadedChallenge, LoadedLesson};

const KNOWN_TOOLS: &[&str] = &["ls", "eza", "grep", "rg"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellConfig {
    pub program: String,
    pub interactive: bool,
}

impl ShellConfig {
    pub fn current_user() -> Self {
        let program = env::var("SHELL")
            .ok()
            .filter(|shell| !shell.trim().is_empty())
            .unwrap_or_else(|| "sh".to_string());
        let interactive = supports_interactive_aliases(&program);

        Self {
            program,
            interactive,
        }
    }

    #[cfg(test)]
    pub fn plain_sh() -> Self {
        Self {
            program: "sh".to_string(),
            interactive: false,
        }
    }

    pub fn command_args<'a>(&self, command: &'a str) -> [&'a str; 2] {
        if self.interactive {
            ["-ic", command]
        } else {
            ["-c", command]
        }
    }

    pub fn non_interactive(&self) -> Self {
        Self {
            program: self.program.clone(),
            interactive: false,
        }
    }

    pub fn description(&self) -> String {
        let flag = if self.interactive { "-ic" } else { "-c" };
        format!("{} {flag}", self.program)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolDetection {
    pub shell: ShellConfig,
    pub tools: BTreeMap<String, ToolStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolStatus {
    pub name: String,
    pub path: Option<String>,
    pub version: Option<String>,
    pub alias: Option<AliasInfo>,
}

impl ToolStatus {
    pub fn available(&self) -> bool {
        self.path.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasInfo {
    pub name: String,
    pub value: String,
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChallengeSuiteSelection {
    pub enabled_tools: BTreeSet<String>,
    pub decisions: Vec<String>,
}

pub fn detect_tools() -> ToolDetection {
    let shell = ShellConfig::current_user();
    let tools = KNOWN_TOOLS
        .iter()
        .map(|name| ((*name).to_string(), detect_tool(&shell, name)))
        .collect();

    ToolDetection { shell, tools }
}

pub fn select_challenge_suites(detection: &ToolDetection) -> Result<ChallengeSuiteSelection> {
    let mut enabled_tools = BTreeSet::new();
    let mut decisions = Vec::new();

    if detection
        .alias_target("ls")
        .is_some_and(|target| target == "eza")
        && detection.available("eza")
    {
        enabled_tools.insert("eza".to_string());
        decisions.push("ls is aliased to eza, so eza challenges are loaded".to_string());
    } else if detection.available("ls") {
        enabled_tools.insert("ls".to_string());
        decisions.push("ls challenges are loaded".to_string());
    } else if detection.available("eza") {
        enabled_tools.insert("eza".to_string());
        decisions.push(
            "ls was not found, but eza is available, so eza challenges are loaded".to_string(),
        );
    } else {
        decisions.push("no ls/eza-compatible listing tool was detected".to_string());
    }

    if detection
        .alias_target("grep")
        .is_some_and(|target| target == "rg")
        && detection.available("rg")
    {
        enabled_tools.insert("rg".to_string());
        decisions.push("grep is aliased to rg, so ripgrep challenges are loaded".to_string());
    } else {
        match (detection.available("grep"), detection.available("rg")) {
            (true, true) => {
                print_detection_summary(detection);
                let choice = ask_search_choice()?;
                enabled_tools.insert(choice.to_string());
                if choice == "rg" {
                    decisions.push(
                        "both grep and ripgrep are available; ripgrep challenges were selected"
                            .to_string(),
                    );
                } else {
                    decisions.push(
                        "both grep and ripgrep are available; grep challenges were selected"
                            .to_string(),
                    );
                }
            }
            (true, false) => {
                enabled_tools.insert("grep".to_string());
                decisions.push("grep challenges are loaded".to_string());
            }
            (false, true) => {
                enabled_tools.insert("rg".to_string());
                decisions.push("ripgrep challenges are loaded".to_string());
            }
            (false, false) => {
                decisions.push("no grep/ripgrep-compatible search tool was detected".to_string());
            }
        }
    }

    Ok(ChallengeSuiteSelection {
        enabled_tools,
        decisions,
    })
}

pub fn filter_challenges(
    challenges: Vec<LoadedChallenge>,
    selection: &ChallengeSuiteSelection,
) -> Vec<LoadedChallenge> {
    challenges
        .into_iter()
        .filter(|loaded| selection.enabled_tools.contains(&loaded.tool))
        .collect()
}

pub fn filter_lessons(
    lessons: Vec<LoadedLesson>,
    selection: &ChallengeSuiteSelection,
) -> Vec<LoadedLesson> {
    lessons
        .into_iter()
        .filter(|loaded| selection.enabled_tools.contains(&loaded.tool))
        .collect()
}

pub fn startup_report(detection: &ToolDetection, selection: &ChallengeSuiteSelection) -> String {
    let mut report = String::from("Tool detection\n");
    report.push_str(&format!("  shell: {}\n", detection.shell.description()));

    for name in KNOWN_TOOLS {
        let Some(tool) = detection.tools.get(*name) else {
            continue;
        };

        let location = tool.path.as_deref().unwrap_or("not found");
        let version = tool.version.as_deref().unwrap_or("version unavailable");
        report.push_str(&format!("  {}: {} ({})", tool.name, location, version));
        if let Some(alias) = &tool.alias {
            report.push_str(&format!(", alias -> {}", alias.value));
        }
        report.push('\n');
    }

    report.push('\n');
    report.push_str("Loaded challenge suites\n");
    for decision in &selection.decisions {
        report.push_str("  ");
        report.push_str(decision);
        report.push('\n');
    }

    report
}

impl ToolDetection {
    fn available(&self, name: &str) -> bool {
        self.tools.get(name).is_some_and(ToolStatus::available)
    }

    fn alias_target(&self, name: &str) -> Option<&str> {
        self.tools
            .get(name)?
            .alias
            .as_ref()
            .map(|alias| alias.target.as_str())
    }
}

fn detect_tool(shell: &ShellConfig, name: &str) -> ToolStatus {
    let path = executable_path(name);
    let version = path.as_deref().or(Some(name)).and_then(command_version);
    let alias = detect_alias(shell, name);

    ToolStatus {
        name: name.to_string(),
        path,
        version,
        alias,
    }
}

fn executable_path(name: &str) -> Option<String> {
    let output = Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {name}"))
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    first_non_empty_line(&String::from_utf8_lossy(&output.stdout))
}

fn command_version(command: &str) -> Option<String> {
    let output = Command::new(command).arg("--version").output().ok()?;
    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    first_non_empty_line(&stdout).or_else(|| first_non_empty_line(&stderr))
}

fn detect_alias(shell: &ShellConfig, name: &str) -> Option<AliasInfo> {
    if !shell.interactive {
        return None;
    }

    let alias_command = format!("alias {name}");
    let args = shell.command_args(&alias_command);
    let output = Command::new(&shell.program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }

    parse_alias_output(name, &String::from_utf8_lossy(&output.stdout))
}

fn parse_alias_output(name: &str, output: &str) -> Option<AliasInfo> {
    for line in output.lines() {
        let line = line.trim().strip_prefix("alias ").unwrap_or(line.trim());
        let Some((alias_name, value)) = line.split_once('=') else {
            continue;
        };
        if alias_name.trim() != name {
            continue;
        }

        let value = trim_shell_quotes(value.trim()).to_string();
        let target = value.split_whitespace().next()?.to_string();
        return Some(AliasInfo {
            name: name.to_string(),
            value,
            target,
        });
    }

    None
}

fn trim_shell_quotes(value: &str) -> &str {
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        let quoted = (bytes[0] == b'\'' && bytes[value.len() - 1] == b'\'')
            || (bytes[0] == b'"' && bytes[value.len() - 1] == b'"');
        if quoted {
            return &value[1..value.len() - 1];
        }
    }

    value
}

fn first_non_empty_line(source: &str) -> Option<String> {
    source
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(ToOwned::to_owned)
}

fn supports_interactive_aliases(program: &str) -> bool {
    let name = Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(program);
    matches!(name, "bash" | "zsh" | "ksh" | "mksh")
}

fn ask_search_choice() -> Result<&'static str> {
    loop {
        print!("Both grep and ripgrep are available. Load grep or ripgrep challenges? [r/g] ");
        io::stdout().flush()?;

        let mut input = String::new();
        if io::stdin().read_line(&mut input)? == 0 {
            println!("ripgrep");
            return Ok("rg");
        }

        match input.trim().to_ascii_lowercase().as_str() {
            "" | "r" | "rg" | "ripgrep" => return Ok("rg"),
            "g" | "grep" => return Ok("grep"),
            _ => println!("Please enter `r` for ripgrep or `g` for grep."),
        }
    }
}

fn print_detection_summary(detection: &ToolDetection) {
    println!(
        "{}",
        startup_report(
            detection,
            &ChallengeSuiteSelection {
                enabled_tools: BTreeSet::new(),
                decisions: Vec::new(),
            }
        )
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(name: &str, available: bool, alias: Option<(&str, &str)>) -> ToolStatus {
        ToolStatus {
            name: name.to_string(),
            path: available.then(|| format!("/usr/bin/{name}")),
            version: available.then(|| format!("{name} 1.0")),
            alias: alias.map(|(value, target)| AliasInfo {
                name: name.to_string(),
                value: value.to_string(),
                target: target.to_string(),
            }),
        }
    }

    #[test]
    fn parses_bash_or_zsh_alias_output() {
        let alias = parse_alias_output("ls", "alias ls='eza --icons --git'\n").expect("alias");

        assert_eq!(alias.value, "eza --icons --git");
        assert_eq!(alias.target, "eza");
    }

    #[test]
    fn selects_eza_when_ls_alias_targets_eza() {
        let detection = ToolDetection {
            shell: ShellConfig::plain_sh(),
            tools: BTreeMap::from([
                (
                    "ls".to_string(),
                    status("ls", true, Some(("eza --icons", "eza"))),
                ),
                ("eza".to_string(), status("eza", true, None)),
                ("grep".to_string(), status("grep", true, None)),
                ("rg".to_string(), status("rg", false, None)),
            ]),
        };

        let selection = select_challenge_suites(&detection).expect("selection");
        assert!(selection.enabled_tools.contains("eza"));
        assert!(!selection.enabled_tools.contains("ls"));
    }

    #[test]
    fn selects_rg_when_grep_alias_targets_rg() {
        let detection = ToolDetection {
            shell: ShellConfig::plain_sh(),
            tools: BTreeMap::from([
                ("ls".to_string(), status("ls", true, None)),
                ("eza".to_string(), status("eza", false, None)),
                ("grep".to_string(), status("grep", true, Some(("rg", "rg")))),
                ("rg".to_string(), status("rg", true, None)),
            ]),
        };

        let selection = select_challenge_suites(&detection).expect("selection");
        assert!(selection.enabled_tools.contains("rg"));
        assert!(!selection.enabled_tools.contains("grep"));
    }
}
