use std::{
    io::{self, Stdout},
    sync::mpsc::{self, Receiver, Sender},
    time::Duration,
};

use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
};
use tokio::sync::oneshot;

use challenge::LoadedChallenge;
use engine::{self, ChallengeRunResult};
use progress::ProgressStore;
use tool_detection::ShellConfig;

type TuiTerminal = Terminal<CrosstermBackend<Stdout>>;

pub async fn run(
    challenges: Vec<LoadedChallenge>,
    progress: ProgressStore,
    shell: ShellConfig,
    startup_report: String,
) -> Result<()> {
    let mut terminal = setup_terminal()?;
    let app_result = App::new(challenges, progress, shell, startup_report)
        .run(&mut terminal)
        .await;
    let restore_result = restore_terminal(&mut terminal);

    match (app_result, restore_result) {
        (Err(error), _) => Err(error),
        (Ok(()), Err(error)) => Err(error),
        (Ok(()), Ok(())) => Ok(()),
    }
}

fn setup_terminal() -> Result<TuiTerminal> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;
    Ok(terminal)
}

fn restore_terminal(terminal: &mut TuiTerminal) -> Result<()> {
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    Ok(())
}

struct App {
    challenges: Vec<LoadedChallenge>,
    selected: usize,
    input: String,
    result: Option<ResultView>,
    running: Option<RunningCommand>,
    progress: ProgressStore,
    shell: ShellConfig,
    tx: Sender<RunMessage>,
    rx: Receiver<RunMessage>,
}

impl App {
    fn new(
        challenges: Vec<LoadedChallenge>,
        progress: ProgressStore,
        shell: ShellConfig,
        startup_report: String,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            challenges,
            selected: 0,
            input: String::new(),
            result: Some(ResultView::Info(startup_report)),
            running: None,
            progress,
            shell,
            tx,
            rx,
        }
    }

    async fn run(&mut self, terminal: &mut TuiTerminal) -> Result<()> {
        loop {
            self.drain_messages();
            terminal.draw(|frame| self.draw(frame))?;

            if event::poll(Duration::from_millis(50))? {
                let Event::Key(key) = event::read()? else {
                    continue;
                };
                if key.kind == KeyEventKind::Press && self.handle_key(key) {
                    break;
                }
            }
        }

        Ok(())
    }

    fn draw(&self, frame: &mut Frame) {
        let [browser_area, challenge_area] = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(34), Constraint::Percentage(66)])
            .areas(frame.area());

        self.draw_browser(frame, browser_area);
        self.draw_challenge(frame, challenge_area);
    }

    fn draw_browser(&self, frame: &mut Frame, area: Rect) {
        let (items, selected_row) = self.browser_rows();
        let mut state = ListState::default();
        state.select(selected_row);

        let list = List::new(items)
            .block(Block::default().borders(Borders::ALL).title(" Challenges "))
            .highlight_style(Style::default().fg(Color::Black).bg(Color::Cyan))
            .highlight_symbol("> ");

        frame.render_stateful_widget(list, area, &mut state);
    }

    fn draw_challenge(&self, frame: &mut Frame, area: Rect) {
        let [prompt_area, input_area, result_area] = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Percentage(42),
                Constraint::Length(3),
                Constraint::Min(6),
            ])
            .areas(area);

        let prompt = Paragraph::new(self.prompt_text())
            .block(self.prompt_block())
            .wrap(Wrap { trim: false });
        frame.render_widget(prompt, prompt_area);

        let input_title = if self.running.is_some() {
            " Command (running) "
        } else {
            " Command "
        };
        let input = Paragraph::new(self.input.as_str()).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(if self.running.is_some() {
                    Style::default().fg(Color::Yellow)
                } else {
                    Style::default()
                })
                .title(input_title),
        );
        frame.render_widget(input, input_area);

        let result = Paragraph::new(self.result_text())
            .block(Block::default().borders(Borders::ALL).title(" Result "))
            .wrap(Wrap { trim: false });
        frame.render_widget(result, result_area);
    }

    fn browser_rows(&self) -> (Vec<ListItem<'static>>, Option<usize>) {
        if self.challenges.is_empty() {
            return (
                vec![ListItem::new(Line::from("No challenges found"))],
                Some(0),
            );
        }

        let mut rows = Vec::new();
        let mut current_tool: Option<&str> = None;
        let mut selected_row = None;

        for (index, loaded) in self.challenges.iter().enumerate() {
            if current_tool != Some(loaded.tool.as_str()) {
                current_tool = Some(loaded.tool.as_str());
                rows.push(
                    ListItem::new(Line::from(Span::styled(
                        loaded.tool.to_uppercase(),
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD),
                    )))
                    .style(Style::default().fg(Color::Cyan)),
                );
            }

            if index == self.selected {
                selected_row = Some(rows.len());
            }

            let marker = if self.progress.is_passed(&loaded.challenge.id) {
                "[x]"
            } else {
                "[ ]"
            };
            let difficulty_style = difficulty_style(&loaded.challenge.difficulty);
            rows.push(ListItem::new(Line::from(vec![
                Span::raw("  "),
                Span::styled(marker, Style::default().fg(Color::Green)),
                Span::styled(
                    format!(" {}", loaded.challenge.title),
                    difficulty_style.add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(" ({})", loaded.challenge.difficulty),
                    difficulty_style,
                ),
            ])));
        }

        (rows, selected_row)
    }

    fn prompt_block(&self) -> Block<'static> {
        let title = self
            .active_challenge()
            .map(|loaded| {
                format!(
                    " {} [{}] ",
                    loaded.challenge.title, loaded.challenge.difficulty
                )
            })
            .unwrap_or_else(|| " Challenge ".to_string());

        Block::default().borders(Borders::ALL).title(title)
    }

    fn prompt_text(&self) -> Text<'static> {
        let Some(loaded) = self.active_challenge() else {
            return Text::from("Add TOML files under challenges/<tool>/ to get started.");
        };

        let mut lines = Vec::new();
        lines.push(Line::from(vec![
            Span::styled("Tool: ", Style::default().fg(Color::Gray)),
            Span::raw(loaded.tool.clone()),
        ]));
        lines.push(Line::from(""));
        for line in loaded.challenge.prompt.lines() {
            lines.push(Line::from(line.to_string()));
        }

        Text::from(lines)
    }

    fn result_text(&self) -> Text<'static> {
        match &self.result {
            None => Text::from("Enter a command and press Enter to run it."),
            Some(ResultView::Running) => Text::from("Running command... Ctrl-C cancels it."),
            Some(ResultView::Cancelling) => Text::from("Cancelling command..."),
            Some(ResultView::Info(info)) => Text::from(info.clone()),
            Some(ResultView::Error(error)) => Text::from(vec![
                Line::styled(
                    "ERROR",
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                ),
                Line::from(error.clone()),
            ]),
            Some(ResultView::Finished(result)) => result.to_text(),
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.cancel_run();
            return false;
        }

        if self.running.is_some() {
            return false;
        }

        match key.code {
            KeyCode::Char('q') if key.modifiers.is_empty() => true,
            KeyCode::Down | KeyCode::Char('j') => {
                self.select_next();
                false
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.select_previous();
                false
            }
            KeyCode::Enter => {
                self.start_run();
                false
            }
            KeyCode::Backspace => {
                self.input.pop();
                false
            }
            KeyCode::Char(character)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.input.push(character);
                false
            }
            _ => false,
        }
    }

    fn select_next(&mut self) {
        if self.challenges.is_empty() {
            return;
        }

        self.selected = (self.selected + 1).min(self.challenges.len() - 1);
        self.input.clear();
        self.result = None;
    }

    fn select_previous(&mut self) {
        if self.challenges.is_empty() {
            return;
        }

        self.selected = self.selected.saturating_sub(1);
        self.input.clear();
        self.result = None;
    }

    fn start_run(&mut self) {
        if self.running.is_some() {
            return;
        }

        let Some(loaded) = self.active_challenge().cloned() else {
            self.result = Some(ResultView::Error("No challenge selected.".to_string()));
            return;
        };

        if self.input.trim().is_empty() {
            self.result = Some(ResultView::Error("Enter a command first.".to_string()));
            return;
        }

        let command = self.input.clone();
        let challenge = loaded.challenge;
        let challenge_id = challenge.id.clone();
        let shell = self.shell.clone();
        let tx = self.tx.clone();
        let (cancel_tx, cancel_rx) = oneshot::channel();

        tokio::spawn(async move {
            let result = engine::run_challenge(&challenge, &command, &shell, Some(cancel_rx))
                .await
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(RunMessage::Finished {
                challenge_id,
                result,
            });
        });

        self.running = Some(RunningCommand { cancel: cancel_tx });
        self.result = Some(ResultView::Running);
    }

    fn cancel_run(&mut self) {
        let Some(running) = self.running.take() else {
            return;
        };

        let _ = running.cancel.send(());
        self.result = Some(ResultView::Cancelling);
    }

    fn drain_messages(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            let RunMessage::Finished {
                challenge_id,
                result,
            } = message;

            self.running = None;
            match result {
                Ok(result) => {
                    let progress_error = if result.verification.passed {
                        self.progress.mark_passed(&challenge_id);
                        self.progress.save().err().map(|error| format!("{error:#}"))
                    } else {
                        None
                    };
                    self.result = Some(ResultView::Finished(FinishedResult::new(
                        result,
                        progress_error,
                    )));
                }
                Err(error) => {
                    self.result = Some(ResultView::Error(error));
                }
            }
        }
    }

    fn active_challenge(&self) -> Option<&LoadedChallenge> {
        self.challenges.get(self.selected)
    }
}

fn difficulty_style(difficulty: &str) -> Style {
    match difficulty.to_ascii_lowercase().as_str() {
        "easy" => Style::default().fg(Color::Green),
        "medium" => Style::default().fg(Color::Yellow),
        "hard" => Style::default().fg(Color::Red),
        _ => Style::default().fg(Color::White),
    }
}

struct RunningCommand {
    cancel: oneshot::Sender<()>,
}

enum RunMessage {
    Finished {
        challenge_id: String,
        result: Result<ChallengeRunResult, String>,
    },
}

enum ResultView {
    Info(String),
    Running,
    Cancelling,
    Finished(FinishedResult),
    Error(String),
}

struct FinishedResult {
    passed: bool,
    message: String,
    status: String,
    duration_ms: u128,
    stdout: String,
    stderr: String,
    diff: String,
    progress_error: Option<String>,
}

impl FinishedResult {
    fn new(result: ChallengeRunResult, progress_error: Option<String>) -> Self {
        Self {
            passed: result.verification.passed,
            message: result.verification.message,
            status: result.command.status.to_string(),
            duration_ms: result.command.duration.as_millis(),
            stdout: result.command.stdout,
            stderr: result.command.stderr,
            diff: result.verification.diff,
            progress_error,
        }
    }

    fn to_text(&self) -> Text<'static> {
        let mut lines = Vec::new();
        let label = if self.passed { "PASS" } else { "FAIL" };
        let label_style = if self.passed {
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
        };

        lines.push(Line::styled(label, label_style));
        lines.push(Line::from(format!(
            "{} in {} ms",
            self.status, self.duration_ms
        )));
        lines.push(Line::from(self.message.clone()));

        if !self.stderr.is_empty() {
            lines.push(Line::from(""));
            lines.push(Line::styled("stderr", Style::default().fg(Color::Yellow)));
            for line in self.stderr.lines() {
                lines.push(Line::from(format!("  {line}")));
            }
        }

        if !self.diff.is_empty() {
            lines.push(Line::from(""));
            lines.push(Line::styled("diff", Style::default().fg(Color::Cyan)));
            for line in self.diff.lines() {
                lines.push(Line::from(line.to_string()));
            }
        } else if !self.stdout.is_empty() {
            lines.push(Line::from(""));
            lines.push(Line::styled("stdout", Style::default().fg(Color::Cyan)));
            for line in self.stdout.lines() {
                lines.push(Line::from(format!("  {line}")));
            }
        }

        if let Some(error) = &self.progress_error {
            lines.push(Line::from(""));
            lines.push(Line::styled(
                "progress save failed",
                Style::default().fg(Color::Yellow),
            ));
            lines.push(Line::from(error.clone()));
        }

        Text::from(lines)
    }
}
