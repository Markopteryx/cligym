use std::{
    cell::Cell,
    io::{self, Stdout},
    sync::mpsc::{self, Receiver, Sender},
    time::Duration,
};

use anyhow::Result;
use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
        KeyModifiers, MouseEvent, MouseEventKind,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
};
use tokio::sync::oneshot;

use challenge::{LoadedChallenge, LoadedLesson};
use engine::{self, ChallengeRunResult, CommandOutput};
use progress::ProgressStore;
use tool_detection::ShellConfig;

type TuiTerminal = Terminal<CrosstermBackend<Stdout>>;

pub async fn run(
    lessons: Vec<LoadedLesson>,
    challenges: Vec<LoadedChallenge>,
    progress: ProgressStore,
    shell: ShellConfig,
    startup_report: String,
) -> Result<()> {
    let mut terminal = setup_terminal()?;
    let app_result = App::new(lessons, challenges, progress, shell, startup_report)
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
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;
    Ok(terminal)
}

fn restore_terminal(terminal: &mut TuiTerminal) -> Result<()> {
    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        DisableMouseCapture,
        LeaveAlternateScreen
    )?;
    terminal.show_cursor()?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Learn,
    Practice,
}

impl Mode {
    fn toggle(self) -> Self {
        match self {
            Self::Learn => Self::Practice,
            Self::Practice => Self::Learn,
        }
    }

    fn browser_title(self) -> &'static str {
        match self {
            Self::Learn => " Lessons ",
            Self::Practice => " Practice ",
        }
    }

    fn input_title(self, running: bool) -> &'static str {
        match (self, running) {
            (Self::Learn, true) => " Try command (running) ",
            (Self::Learn, false) => " Try command ",
            (Self::Practice, true) => " Command (running) ",
            (Self::Practice, false) => " Command ",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    Browser,
    CommandInput,
    Output,
}

#[derive(Debug, Clone, Copy)]
struct PaneAreas {
    path: Rect,
    list: Rect,
    prompt: Rect,
    input: Rect,
    output: Rect,
    result: Rect,
}

struct App {
    lessons: Vec<LoadedLesson>,
    challenges: Vec<LoadedChallenge>,
    mode: Mode,
    selected_lesson: usize,
    selected_challenge: usize,
    focus: Focus,
    input: String,
    input_cursor: usize,
    output_scroll: u16,
    last_panes: Cell<Option<PaneAreas>>,
    result: Option<ResultView>,
    running: Option<RunningCommand>,
    progress: ProgressStore,
    shell: ShellConfig,
    tx: Sender<RunMessage>,
    rx: Receiver<RunMessage>,
}

impl App {
    fn new(
        lessons: Vec<LoadedLesson>,
        challenges: Vec<LoadedChallenge>,
        progress: ProgressStore,
        shell: ShellConfig,
        startup_report: String,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut info = startup_report;
        info.push_str("\nPaths\n");
        info.push_str(
            "  Learn: pick a tool lesson, type an example command, and inspect the real output.\n",
        );
        info.push_str("  Practice: solve challenges and get pass/fail feedback.\n");

        Self {
            lessons,
            challenges,
            mode: Mode::Learn,
            selected_lesson: 0,
            selected_challenge: 0,
            focus: Focus::Browser,
            input: String::new(),
            input_cursor: 0,
            output_scroll: 0,
            last_panes: Cell::new(None),
            result: Some(ResultView::Info(info)),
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
                match event::read()? {
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        if self.handle_key(key) {
                            break;
                        }
                    }
                    Event::Mouse(mouse) => {
                        self.handle_mouse(mouse);
                    }
                    _ => {}
                }
            }
        }

        Ok(())
    }

    fn draw(&self, frame: &mut Frame) {
        let [browser_area, workspace_area] = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(35), Constraint::Percentage(65)])
            .areas(frame.area());

        let [path_area, list_area, prompt_area] = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Percentage(48),
                Constraint::Min(7),
            ])
            .areas(browser_area);
        let [input_area, output_area, result_area] = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Min(6),
                Constraint::Length(6),
            ])
            .areas(workspace_area);

        self.last_panes.set(Some(PaneAreas {
            path: path_area,
            list: list_area,
            prompt: prompt_area,
            input: input_area,
            output: output_area,
            result: result_area,
        }));

        self.draw_browser(frame, path_area, list_area, prompt_area);
        self.draw_workspace(frame, input_area, output_area, result_area);
    }

    fn draw_browser(&self, frame: &mut Frame, path_area: Rect, list_area: Rect, prompt_area: Rect) {
        let path = Paragraph::new(Line::from(vec![
            path_span("Learn", self.mode == Mode::Learn),
            Span::raw("  "),
            path_span("Practice", self.mode == Mode::Practice),
            Span::styled("  Tab", Style::default().fg(Color::DarkGray)),
        ]))
        .block(Block::default().borders(Borders::ALL).title(" Path "));
        frame.render_widget(path, path_area);

        let (items, selected_row) = self.browser_rows();
        let mut state = ListState::default();
        state.select(selected_row);

        let list = List::new(items)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(self.browser_border_style())
                    .title(self.mode.browser_title()),
            )
            .highlight_style(Style::default().fg(Color::Black).bg(Color::Cyan))
            .highlight_symbol("> ");

        frame.render_stateful_widget(list, list_area, &mut state);

        let prompt = Paragraph::new(self.prompt_text())
            .block(self.prompt_block())
            .wrap(Wrap { trim: false });
        frame.render_widget(prompt, prompt_area);
    }

    fn draw_workspace(
        &self,
        frame: &mut Frame,
        input_area: Rect,
        output_area: Rect,
        result_area: Rect,
    ) {
        let input_scroll = self.input_horizontal_scroll(input_area);
        let input = Paragraph::new(self.input.as_str())
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(self.input_border_style())
                    .title(self.mode.input_title(self.running.is_some())),
            )
            .scroll((0, input_scroll));
        frame.render_widget(input, input_area);
        if self.focus == Focus::CommandInput {
            if let Some(position) = self.input_cursor_position(input_area, input_scroll) {
                frame.set_cursor_position(position);
            }
        }

        let output_scroll = self
            .output_scroll
            .min(self.max_output_scroll_for(output_area));
        let output = Paragraph::new(self.output_text())
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(self.output_border_style())
                    .title(" Stdout "),
            )
            .scroll((output_scroll, 0))
            .wrap(Wrap { trim: false });
        frame.render_widget(output, output_area);

        let result = Paragraph::new(self.result_text())
            .block(Block::default().borders(Borders::ALL).title(" Result "))
            .wrap(Wrap { trim: false });
        frame.render_widget(result, result_area);
    }

    fn browser_rows(&self) -> (Vec<ListItem<'static>>, Option<usize>) {
        match self.mode {
            Mode::Learn => self.lesson_rows(),
            Mode::Practice => self.practice_rows(),
        }
    }

    fn lesson_rows(&self) -> (Vec<ListItem<'static>>, Option<usize>) {
        if self.lessons.is_empty() {
            return (vec![ListItem::new(Line::from("No lessons found"))], Some(0));
        }

        let mut rows = Vec::new();
        let mut current_tool: Option<&str> = None;
        let mut selected_row = None;

        for (index, loaded) in self.lessons.iter().enumerate() {
            if current_tool != Some(loaded.tool.as_str()) {
                current_tool = Some(loaded.tool.as_str());
                rows.push(tool_heading(&loaded.tool));
            }

            if index == self.selected_lesson {
                selected_row = Some(rows.len());
            }

            let marker = if self.progress.is_lesson_completed(&loaded.lesson.id) {
                "[x]"
            } else {
                "[ ]"
            };
            rows.push(ListItem::new(Line::from(vec![
                Span::raw("  "),
                Span::styled(marker, Style::default().fg(Color::Green)),
                Span::styled(
                    format!(" {}", loaded.lesson.title),
                    Style::default().add_modifier(Modifier::BOLD),
                ),
            ])));
        }

        (rows, selected_row)
    }

    fn practice_rows(&self) -> (Vec<ListItem<'static>>, Option<usize>) {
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
                rows.push(tool_heading(&loaded.tool));
            }

            if index == self.selected_challenge {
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
        let title = match self.mode {
            Mode::Learn => self
                .active_lesson()
                .map(|loaded| format!(" Learn: {} ", loaded.lesson.title))
                .unwrap_or_else(|| " Learn ".to_string()),
            Mode::Practice => self
                .active_challenge()
                .map(|loaded| {
                    format!(
                        " Practice: {} [{}] ",
                        loaded.challenge.title, loaded.challenge.difficulty
                    )
                })
                .unwrap_or_else(|| " Practice ".to_string()),
        };

        Block::default().borders(Borders::ALL).title(title)
    }

    fn prompt_text(&self) -> Text<'static> {
        match self.mode {
            Mode::Learn => self.lesson_text(),
            Mode::Practice => self.practice_text(),
        }
    }

    fn lesson_text(&self) -> Text<'static> {
        let Some(loaded) = self.active_lesson() else {
            return Text::from("Add TOML files under lessons/<tool>/ to get started.");
        };

        let mut lines = Vec::new();
        lines.push(Line::from(vec![
            Span::styled("Tool: ", Style::default().fg(Color::Gray)),
            Span::raw(loaded.tool.clone()),
        ]));
        lines.push(Line::from(vec![Span::styled(
            loaded.lesson.summary.clone(),
            Style::default().fg(Color::Cyan),
        )]));
        lines.push(Line::from(""));
        for line in loaded.lesson.body.lines() {
            lines.push(Line::from(line.to_string()));
        }

        if !loaded.lesson.examples.is_empty() {
            lines.push(Line::from(""));
            lines.push(Line::styled(
                "Try",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ));
            for example in &loaded.lesson.examples {
                lines.push(Line::from(vec![
                    Span::styled("  $ ", Style::default().fg(Color::DarkGray)),
                    Span::styled(example.command.clone(), Style::default().fg(Color::Yellow)),
                    Span::styled(" - ", Style::default().fg(Color::DarkGray)),
                    Span::raw(example.explanation.clone()),
                ]));
            }
        }

        if !loaded.lesson.fixtures.is_empty() {
            lines.push(Line::from(""));
            lines.push(Line::styled("Files", Style::default().fg(Color::Gray)));
            for fixture in &loaded.lesson.fixtures {
                lines.push(Line::from(format!("  {}", fixture.path)));
            }
        }

        Text::from(lines)
    }

    fn practice_text(&self) -> Text<'static> {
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

    fn output_text(&self) -> Text<'static> {
        Text::from(self.output_lines())
    }

    fn output_lines(&self) -> Vec<Line<'static>> {
        match &self.result {
            None => vec![Line::from(
                "Command output will appear here after a command runs.",
            )],
            Some(ResultView::Running) => vec![
                Line::styled(
                    "Running command...",
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Line::from("Ctrl-C cancels it."),
            ],
            Some(ResultView::Cancelling) => vec![Line::from("Cancelling command...")],
            Some(ResultView::Info(info)) => lines_from_text(info),
            Some(ResultView::Error(error)) => vec![
                Line::styled(
                    "ERROR",
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                ),
                Line::from(error.clone()),
            ],
            Some(ResultView::PracticeFinished(result)) => result.output_lines(),
            Some(ResultView::LessonFinished(result)) => result.output_lines(),
        }
    }

    fn result_text(&self) -> Text<'static> {
        Text::from(self.result_lines())
    }

    fn result_lines(&self) -> Vec<Line<'static>> {
        match &self.result {
            None => match self.mode {
                Mode::Learn => vec![
                    Line::styled("READY", Style::default().fg(Color::Cyan)),
                    Line::from("Press Enter on a lesson to type a command."),
                ],
                Mode::Practice => vec![
                    Line::styled("READY", Style::default().fg(Color::Cyan)),
                    Line::from("Press Enter on a challenge to type a command."),
                ],
            },
            Some(ResultView::Running) => vec![
                Line::styled(
                    "RUNNING",
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Line::from("Ctrl-C cancels it."),
            ],
            Some(ResultView::Cancelling) => vec![Line::from("Cancelling command...")],
            Some(ResultView::Info(_)) => vec![
                Line::styled("READY", Style::default().fg(Color::Cyan)),
                Line::from("Press Enter on an entry to open command input."),
            ],
            Some(ResultView::Error(error)) => vec![
                Line::styled(
                    "ERROR",
                    Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
                ),
                Line::from(error.clone()),
            ],
            Some(ResultView::PracticeFinished(result)) => result.result_lines(),
            Some(ResultView::LessonFinished(result)) => result.result_lines(),
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            if self.running.is_some() {
                self.cancel_run();
                return false;
            }
            return true;
        }

        if self.running.is_some() {
            return false;
        }

        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('q') {
            return true;
        }

        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            self.switch_mode();
            return false;
        }

        match self.focus {
            Focus::Browser => self.handle_browser_key(key),
            Focus::CommandInput => self.handle_command_key(key),
            Focus::Output => self.handle_output_key(key),
        }
    }

    fn handle_browser_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Esc => true,
            KeyCode::Down => {
                self.select_next();
                false
            }
            KeyCode::Up => {
                self.select_previous();
                false
            }
            KeyCode::Enter => {
                self.focus = Focus::CommandInput;
                false
            }
            _ => false,
        }
    }

    fn handle_command_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Esc => {
                self.focus = Focus::Browser;
                false
            }
            KeyCode::Enter => {
                self.start_run();
                false
            }
            KeyCode::Backspace => {
                self.backspace_input();
                false
            }
            KeyCode::Delete => {
                self.delete_input();
                false
            }
            KeyCode::Left => {
                self.move_input_cursor_left();
                false
            }
            KeyCode::Right => {
                self.move_input_cursor_right();
                false
            }
            KeyCode::Home => {
                self.input_cursor = 0;
                false
            }
            KeyCode::End => {
                self.input_cursor = self.input_char_count();
                false
            }
            KeyCode::Char(character)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.insert_input_char(character);
                false
            }
            _ => false,
        }
    }

    fn handle_output_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Enter | KeyCode::Esc => {
                self.focus = Focus::CommandInput;
                false
            }
            KeyCode::PageDown => {
                self.scroll_output_down(self.output_page_lines());
                false
            }
            KeyCode::PageUp => {
                self.scroll_output_up(self.output_page_lines());
                false
            }
            KeyCode::Down => {
                self.scroll_output_down(1);
                false
            }
            KeyCode::Up => {
                self.scroll_output_up(1);
                false
            }
            KeyCode::Home => {
                self.output_scroll = 0;
                false
            }
            KeyCode::End => {
                self.output_scroll = self.max_output_scroll();
                false
            }
            _ => false,
        }
    }

    fn handle_mouse(&mut self, mouse: MouseEvent) {
        let Some(areas) = self.last_panes.get() else {
            return;
        };

        match mouse.kind {
            MouseEventKind::Down(_) => {
                if rect_contains(areas.input, mouse.column, mouse.row) {
                    self.focus = Focus::CommandInput;
                    self.set_input_cursor_from_column(areas.input, mouse.column);
                } else if rect_contains(areas.output, mouse.column, mouse.row)
                    || rect_contains(areas.result, mouse.column, mouse.row)
                {
                    self.focus = Focus::Output;
                } else if rect_contains(areas.path, mouse.column, mouse.row)
                    || rect_contains(areas.list, mouse.column, mouse.row)
                    || rect_contains(areas.prompt, mouse.column, mouse.row)
                {
                    self.focus = Focus::Browser;
                }
            }
            MouseEventKind::ScrollDown => {
                if self.focus == Focus::Output
                    || rect_contains(areas.output, mouse.column, mouse.row)
                {
                    self.focus = Focus::Output;
                    self.scroll_output_down(3);
                }
            }
            MouseEventKind::ScrollUp => {
                if self.focus == Focus::Output
                    || rect_contains(areas.output, mouse.column, mouse.row)
                {
                    self.focus = Focus::Output;
                    self.scroll_output_up(3);
                }
            }
            _ => {}
        }
    }

    fn switch_mode(&mut self) {
        self.mode = self.mode.toggle();
        self.clear_input();
        self.result = None;
        self.focus = Focus::Browser;
        self.output_scroll = 0;
    }

    fn select_next(&mut self) {
        match self.mode {
            Mode::Learn => {
                if self.lessons.is_empty() {
                    return;
                }
                self.selected_lesson = (self.selected_lesson + 1).min(self.lessons.len() - 1);
            }
            Mode::Practice => {
                if self.challenges.is_empty() {
                    return;
                }
                self.selected_challenge =
                    (self.selected_challenge + 1).min(self.challenges.len() - 1);
            }
        }
        self.clear_input();
        self.result = None;
        self.output_scroll = 0;
    }

    fn select_previous(&mut self) {
        match self.mode {
            Mode::Learn => {
                if self.lessons.is_empty() {
                    return;
                }
                self.selected_lesson = self.selected_lesson.saturating_sub(1);
            }
            Mode::Practice => {
                if self.challenges.is_empty() {
                    return;
                }
                self.selected_challenge = self.selected_challenge.saturating_sub(1);
            }
        }
        self.clear_input();
        self.result = None;
        self.output_scroll = 0;
    }

    fn start_run(&mut self) {
        match self.mode {
            Mode::Learn => self.start_lesson_run(),
            Mode::Practice => self.start_practice_run(),
        }
    }

    fn start_lesson_run(&mut self) {
        if self.running.is_some() {
            return;
        }

        let Some(loaded) = self.active_lesson().cloned() else {
            self.result = Some(ResultView::Error("No lesson selected.".to_string()));
            self.output_scroll = 0;
            return;
        };

        if self.input.trim().is_empty() {
            self.result = Some(ResultView::Error("Enter a command first.".to_string()));
            self.output_scroll = 0;
            return;
        }

        let command = self.input.clone();
        let lesson_id = loaded.lesson.id.clone();
        let fixtures = loaded.lesson.fixtures;
        let shell = self.shell.clone();
        let tx = self.tx.clone();
        let (cancel_tx, cancel_rx) = oneshot::channel();

        tokio::spawn(async move {
            let result = engine::run_lesson(&fixtures, &command, &shell, Some(cancel_rx))
                .await
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(RunMessage::LessonFinished { lesson_id, result });
        });

        self.running = Some(RunningCommand { cancel: cancel_tx });
        self.result = Some(ResultView::Running);
        self.focus = Focus::Output;
        self.output_scroll = 0;
    }

    fn start_practice_run(&mut self) {
        if self.running.is_some() {
            return;
        }

        let Some(loaded) = self.active_challenge().cloned() else {
            self.result = Some(ResultView::Error("No challenge selected.".to_string()));
            self.output_scroll = 0;
            return;
        };

        if self.input.trim().is_empty() {
            self.result = Some(ResultView::Error("Enter a command first.".to_string()));
            self.output_scroll = 0;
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
            let _ = tx.send(RunMessage::PracticeFinished {
                challenge_id,
                result,
            });
        });

        self.running = Some(RunningCommand { cancel: cancel_tx });
        self.result = Some(ResultView::Running);
        self.focus = Focus::Output;
        self.output_scroll = 0;
    }

    fn cancel_run(&mut self) {
        let Some(running) = self.running.take() else {
            return;
        };

        let _ = running.cancel.send(());
        self.result = Some(ResultView::Cancelling);
        self.output_scroll = 0;
    }

    fn drain_messages(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            self.running = None;
            match message {
                RunMessage::LessonFinished { lesson_id, result } => match result {
                    Ok(result) => {
                        let progress_error = if result.status.is_success() {
                            self.progress
                                .mark_lesson_completed(lesson_id)
                                .err()
                                .map(|error| format!("{error:#}"))
                        } else {
                            None
                        };
                        self.result = Some(ResultView::LessonFinished(CommandResult::new(
                            result,
                            progress_error,
                        )));
                        self.focus_after_run();
                    }
                    Err(error) => {
                        self.result = Some(ResultView::Error(error));
                        self.focus = Focus::CommandInput;
                        self.output_scroll = 0;
                    }
                },
                RunMessage::PracticeFinished {
                    challenge_id,
                    result,
                } => match result {
                    Ok(result) => {
                        let progress_error = if result.verification.passed {
                            self.progress
                                .mark_passed(challenge_id)
                                .err()
                                .map(|error| format!("{error:#}"))
                        } else {
                            None
                        };
                        self.result = Some(ResultView::PracticeFinished(PracticeResult::new(
                            result,
                            progress_error,
                        )));
                        self.focus_after_run();
                    }
                    Err(error) => {
                        self.result = Some(ResultView::Error(error));
                        self.focus = Focus::CommandInput;
                        self.output_scroll = 0;
                    }
                },
            }
        }
    }

    fn focus_after_run(&mut self) {
        self.output_scroll = 0;
        self.focus = if self.result_has_output() {
            Focus::Output
        } else {
            Focus::CommandInput
        };
    }

    fn result_has_output(&self) -> bool {
        match &self.result {
            Some(ResultView::LessonFinished(result)) => result.has_output(),
            Some(ResultView::PracticeFinished(result)) => result.has_output(),
            _ => false,
        }
    }

    fn browser_border_style(&self) -> Style {
        if self.focus == Focus::Browser {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default()
        }
    }

    fn input_border_style(&self) -> Style {
        if self.running.is_some() {
            Style::default().fg(Color::Yellow)
        } else if self.focus == Focus::CommandInput {
            Style::default().fg(Color::Green)
        } else {
            Style::default()
        }
    }

    fn input_horizontal_scroll(&self, area: Rect) -> u16 {
        let input_width = usize::from(area.width.saturating_sub(2));
        if input_width == 0 {
            return 0;
        }

        let cursor = self.input_cursor.min(self.input_char_count());
        if cursor >= input_width {
            usize_to_u16(cursor + 1 - input_width)
        } else {
            0
        }
    }

    fn input_cursor_position(&self, area: Rect, input_scroll: u16) -> Option<Position> {
        if area.width <= 2 || area.height <= 2 {
            return None;
        }

        let input_width = usize::from(area.width - 2);
        let cursor = self.input_cursor.min(self.input_char_count());
        let cursor_offset = cursor
            .saturating_sub(usize::from(input_scroll))
            .min(input_width - 1);

        Some(Position::new(
            area.x + 1 + usize_to_u16(cursor_offset),
            area.y + 1,
        ))
    }

    fn clear_input(&mut self) {
        self.input.clear();
        self.input_cursor = 0;
    }

    fn insert_input_char(&mut self, character: char) {
        let cursor = self.input_cursor.min(self.input_char_count());
        let byte_index = byte_index_for_char(&self.input, cursor);
        self.input.insert(byte_index, character);
        self.input_cursor = cursor + 1;
    }

    fn backspace_input(&mut self) {
        let cursor = self.input_cursor.min(self.input_char_count());
        if cursor == 0 {
            return;
        }

        self.remove_input_char(cursor - 1);
        self.input_cursor = cursor - 1;
    }

    fn delete_input(&mut self) {
        let cursor = self.input_cursor.min(self.input_char_count());
        if cursor >= self.input_char_count() {
            return;
        }

        self.remove_input_char(cursor);
        self.input_cursor = cursor;
    }

    fn remove_input_char(&mut self, char_index: usize) {
        let start = byte_index_for_char(&self.input, char_index);
        let end = byte_index_for_char(&self.input, char_index + 1);
        self.input.replace_range(start..end, "");
    }

    fn move_input_cursor_left(&mut self) {
        self.input_cursor = self.input_cursor.saturating_sub(1);
    }

    fn move_input_cursor_right(&mut self) {
        self.input_cursor = (self.input_cursor + 1).min(self.input_char_count());
    }

    fn set_input_cursor_from_column(&mut self, area: Rect, column: u16) {
        let input_start = area.x.saturating_add(1);
        let input_offset = column.saturating_sub(input_start);
        let scroll = usize::from(self.input_horizontal_scroll(area));
        self.input_cursor = (scroll + usize::from(input_offset)).min(self.input_char_count());
    }

    fn input_char_count(&self) -> usize {
        self.input.chars().count()
    }

    fn output_border_style(&self) -> Style {
        if self.running.is_some() {
            Style::default().fg(Color::Yellow)
        } else if self.focus == Focus::Output {
            Style::default().fg(Color::Cyan)
        } else {
            Style::default()
        }
    }

    fn output_page_lines(&self) -> u16 {
        self.last_panes
            .get()
            .map(|areas| areas.output.height.saturating_sub(2).max(1))
            .unwrap_or(6)
    }

    fn max_output_scroll(&self) -> u16 {
        self.last_panes
            .get()
            .map(|areas| self.max_output_scroll_for(areas.output))
            .unwrap_or(0)
    }

    fn max_output_scroll_for(&self, area: Rect) -> u16 {
        let visible_lines = usize::from(area.height.saturating_sub(2));
        let max_scroll = self
            .output_display_line_count_for(area)
            .saturating_sub(visible_lines);
        usize_to_u16(max_scroll)
    }

    fn output_display_line_count_for(&self, area: Rect) -> usize {
        let content_width = usize::from(area.width.saturating_sub(2)).max(1);

        self.output_lines()
            .iter()
            .map(|line| {
                let width = line.width();
                if width == 0 {
                    1
                } else {
                    width.div_ceil(content_width)
                }
            })
            .sum()
    }

    fn scroll_output_down(&mut self, amount: u16) {
        self.output_scroll = self
            .output_scroll
            .saturating_add(amount)
            .min(self.max_output_scroll());
    }

    fn scroll_output_up(&mut self, amount: u16) {
        self.output_scroll = self.output_scroll.saturating_sub(amount);
    }

    fn active_lesson(&self) -> Option<&LoadedLesson> {
        self.lessons.get(self.selected_lesson)
    }

    fn active_challenge(&self) -> Option<&LoadedChallenge> {
        self.challenges.get(self.selected_challenge)
    }
}

fn rect_contains(area: Rect, column: u16, row: u16) -> bool {
    column >= area.x
        && column < area.x.saturating_add(area.width)
        && row >= area.y
        && row < area.y.saturating_add(area.height)
}

fn lines_from_text(text: &str) -> Vec<Line<'static>> {
    let lines = text
        .lines()
        .map(|line| Line::from(line.to_string()))
        .collect::<Vec<_>>();

    if lines.is_empty() {
        vec![Line::from("")]
    } else {
        lines
    }
}

fn usize_to_u16(value: usize) -> u16 {
    u16::try_from(value).unwrap_or(u16::MAX)
}

fn byte_index_for_char(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .map(|(byte_index, _)| byte_index)
        .nth(char_index)
        .unwrap_or(text.len())
}

fn path_span(label: &'static str, active: bool) -> Span<'static> {
    if active {
        Span::styled(
            format!(" {label} "),
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(format!(" {label} "), Style::default().fg(Color::Gray))
    }
}

fn tool_heading(tool: &str) -> ListItem<'static> {
    ListItem::new(Line::from(Span::styled(
        tool.to_uppercase(),
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    )))
    .style(Style::default().fg(Color::Cyan))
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
    LessonFinished {
        lesson_id: String,
        result: Result<CommandOutput, String>,
    },
    PracticeFinished {
        challenge_id: String,
        result: Result<ChallengeRunResult, String>,
    },
}

enum ResultView {
    Info(String),
    Running,
    Cancelling,
    LessonFinished(CommandResult),
    PracticeFinished(PracticeResult),
    Error(String),
}

struct CommandResult {
    completed: bool,
    status: String,
    duration_ms: u128,
    stdout: String,
    stderr: String,
    progress_error: Option<String>,
}

impl CommandResult {
    fn new(result: CommandOutput, progress_error: Option<String>) -> Self {
        Self {
            completed: result.status.is_success(),
            status: result.status.to_string(),
            duration_ms: result.duration.as_millis(),
            stdout: result.stdout,
            stderr: result.stderr,
            progress_error,
        }
    }

    fn has_output(&self) -> bool {
        !self.stdout.is_empty() || !self.stderr.is_empty()
    }

    fn output_lines(&self) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        append_command_output(&mut lines, &self.stdout, &self.stderr);
        lines
    }

    fn result_lines(&self) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        let label = if self.completed { "COMPLETE" } else { "RAN" };
        let label_style = if self.completed {
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        };

        lines.push(Line::styled(label, label_style));
        lines.push(Line::from(format!(
            "{} in {} ms",
            self.status, self.duration_ms
        )));
        append_progress_error(&mut lines, self.progress_error.as_deref());

        lines
    }
}

struct PracticeResult {
    passed: bool,
    message: String,
    status: String,
    duration_ms: u128,
    stdout: String,
    stderr: String,
    diff: String,
    progress_error: Option<String>,
}

impl PracticeResult {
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

    fn has_output(&self) -> bool {
        !self.stdout.is_empty() || !self.stderr.is_empty()
    }

    fn output_lines(&self) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        append_command_output(&mut lines, &self.stdout, &self.stderr);
        lines
    }

    fn result_lines(&self) -> Vec<Line<'static>> {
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

        append_diff_summary(&mut lines, &self.diff, 3);
        append_progress_error(&mut lines, self.progress_error.as_deref());

        lines
    }
}

fn append_command_output(lines: &mut Vec<Line<'static>>, stdout: &str, stderr: &str) {
    let mut wrote_output = false;
    if !stdout.is_empty() {
        for line in stdout.lines() {
            lines.push(Line::from(line.to_string()));
        }
        wrote_output = true;
    }

    if !stderr.is_empty() {
        if wrote_output {
            lines.push(Line::from(""));
        }
        lines.push(Line::styled("stderr", Style::default().fg(Color::Yellow)));
        for line in stderr.lines() {
            lines.push(Line::from(format!("  {line}")));
        }
        wrote_output = true;
    }

    if !wrote_output {
        lines.push(Line::from("(no output)"));
    }
}

fn append_diff_summary(lines: &mut Vec<Line<'static>>, diff: &str, max_lines: usize) {
    if diff.is_empty() {
        return;
    }

    lines.push(Line::from(""));
    lines.push(Line::styled("diff", Style::default().fg(Color::Cyan)));
    for (index, line) in diff.lines().enumerate() {
        if index == max_lines {
            lines.push(Line::from("  ..."));
            break;
        }
        lines.push(Line::from(line.to_string()));
    }
}

fn append_progress_error(lines: &mut Vec<Line<'static>>, error: Option<&str>) {
    if let Some(error) = error {
        lines.push(Line::from(""));
        lines.push(Line::styled(
            "progress save failed",
            Style::default().fg(Color::Yellow),
        ));
        lines.push(Line::from(error.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, time::Duration};

    use challenge::{Lesson, LoadedLesson};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
    use engine::executor::RunStatus;
    use tempfile::tempdir;

    use super::*;

    fn app_for_tests() -> App {
        let dir = tempdir().expect("tempdir");
        let progress =
            ProgressStore::load(dir.path().join("progress.sqlite")).expect("progress loads");

        App::new(
            vec![
                lesson("ls-001", "Listing basics"),
                lesson("grep-001", "Searching lines"),
            ],
            Vec::new(),
            progress,
            ShellConfig {
                program: "sh".to_string(),
                interactive: false,
            },
            String::new(),
        )
    }

    fn lesson(id: &str, title: &str) -> LoadedLesson {
        LoadedLesson {
            tool: "ls".to_string(),
            path: PathBuf::new(),
            lesson: Lesson {
                id: id.to_string(),
                title: title.to_string(),
                summary: String::new(),
                body: String::new(),
                examples: Vec::new(),
                fixtures: Vec::new(),
            },
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn panes_for_tests() -> PaneAreas {
        PaneAreas {
            path: Rect::new(0, 0, 20, 3),
            list: Rect::new(0, 3, 20, 12),
            prompt: Rect::new(0, 15, 20, 8),
            input: Rect::new(20, 0, 60, 3),
            output: Rect::new(20, 3, 60, 10),
            result: Rect::new(20, 13, 60, 6),
        }
    }

    fn output_result(line_count: usize) -> ResultView {
        let stdout = (0..line_count)
            .map(|index| format!("line {index}"))
            .collect::<Vec<_>>()
            .join("\n");

        ResultView::LessonFinished(CommandResult {
            completed: true,
            status: "exit 0".to_string(),
            duration_ms: 1,
            stdout,
            stderr: String::new(),
            progress_error: None,
        })
    }

    #[test]
    fn plain_q_j_and_k_require_command_focus() {
        let mut app = app_for_tests();

        assert!(!app.handle_key(key(KeyCode::Char('q'))));
        assert!(!app.handle_key(key(KeyCode::Char('j'))));
        assert!(!app.handle_key(key(KeyCode::Char('k'))));

        assert_eq!(app.input, "");
        assert_eq!(app.selected_lesson, 0);

        assert!(!app.handle_key(key(KeyCode::Enter)));
        assert_eq!(app.focus, Focus::CommandInput);

        assert!(!app.handle_key(key(KeyCode::Char('q'))));
        assert!(!app.handle_key(key(KeyCode::Char('j'))));
        assert!(!app.handle_key(key(KeyCode::Char('k'))));

        assert_eq!(app.input, "qjk");
        assert_eq!(app.input_cursor, 3);
    }

    #[test]
    fn arrows_still_navigate_lessons() {
        let mut app = app_for_tests();

        assert!(!app.handle_key(key(KeyCode::Down)));
        assert_eq!(app.selected_lesson, 1);

        assert!(!app.handle_key(key(KeyCode::Up)));
        assert_eq!(app.selected_lesson, 0);
    }

    #[test]
    fn enter_from_browser_focuses_command_input() {
        let mut app = app_for_tests();

        assert_eq!(app.focus, Focus::Browser);
        assert!(!app.handle_key(key(KeyCode::Enter)));

        assert_eq!(app.focus, Focus::CommandInput);
        assert!(app.running.is_none());
    }

    #[tokio::test]
    async fn enter_from_command_input_starts_non_empty_run() {
        let mut app = app_for_tests();
        app.focus = Focus::CommandInput;
        app.input = "printf ok".to_string();

        assert!(!app.handle_key(key(KeyCode::Enter)));

        assert!(app.running.is_some());
        assert_eq!(app.focus, Focus::Output);
    }

    #[test]
    fn esc_from_command_input_returns_to_browser_and_preserves_input() {
        let mut app = app_for_tests();
        app.focus = Focus::CommandInput;
        app.input = "ls -la".to_string();
        app.input_cursor = app.input_char_count();

        assert!(!app.handle_key(key(KeyCode::Esc)));

        assert_eq!(app.focus, Focus::Browser);
        assert_eq!(app.input, "ls -la");
    }

    #[test]
    fn command_input_arrows_insert_at_cursor() {
        let mut app = app_for_tests();
        app.focus = Focus::CommandInput;

        for character in ['a', 'b', 'c'] {
            assert!(!app.handle_key(key(KeyCode::Char(character))));
        }
        assert!(!app.handle_key(key(KeyCode::Left)));
        assert!(!app.handle_key(key(KeyCode::Left)));
        assert!(!app.handle_key(key(KeyCode::Char('X'))));

        assert_eq!(app.input, "aXbc");
        assert_eq!(app.input_cursor, 2);
    }

    #[test]
    fn command_input_backspace_and_delete_use_cursor() {
        let mut app = app_for_tests();
        app.focus = Focus::CommandInput;

        for character in ['a', 'b', 'c', 'd'] {
            assert!(!app.handle_key(key(KeyCode::Char(character))));
        }
        assert!(!app.handle_key(key(KeyCode::Left)));
        assert!(!app.handle_key(key(KeyCode::Left)));
        assert!(!app.handle_key(key(KeyCode::Backspace)));
        assert_eq!(app.input, "acd");
        assert_eq!(app.input_cursor, 1);

        assert!(!app.handle_key(key(KeyCode::Delete)));
        assert_eq!(app.input, "ad");
        assert_eq!(app.input_cursor, 1);
    }

    #[test]
    fn command_input_home_and_end_move_cursor() {
        let mut app = app_for_tests();
        app.focus = Focus::CommandInput;

        for character in ['l', 's'] {
            assert!(!app.handle_key(key(KeyCode::Char(character))));
        }
        assert!(!app.handle_key(key(KeyCode::Home)));
        assert!(!app.handle_key(key(KeyCode::Char('e'))));
        assert!(!app.handle_key(key(KeyCode::End)));
        assert!(!app.handle_key(key(KeyCode::Char('a'))));

        assert_eq!(app.input, "elsa");
        assert_eq!(app.input_cursor, 4);
    }

    #[test]
    fn selection_changes_clear_stale_input_and_result() {
        let mut app = app_for_tests();
        app.focus = Focus::CommandInput;
        app.input = "ls".to_string();
        app.input_cursor = app.input_char_count();
        app.result = Some(output_result(3));

        app.select_next();

        assert_eq!(app.input, "");
        assert_eq!(app.input_cursor, 0);
        assert!(app.result.is_none());
        assert_eq!(app.output_scroll, 0);
    }

    #[test]
    fn mouse_wheel_over_output_scrolls_output() {
        let mut app = app_for_tests();
        app.result = Some(output_result(30));
        app.last_panes.set(Some(panes_for_tests()));

        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 30,
            row: 5,
            modifiers: KeyModifiers::NONE,
        });

        assert_eq!(app.focus, Focus::Output);
        assert!(app.output_scroll > 0);
    }

    #[test]
    fn command_completion_with_output_focuses_output_and_resets_scroll() {
        let mut app = app_for_tests();
        app.output_scroll = 5;
        app.tx
            .send(RunMessage::LessonFinished {
                lesson_id: "ls-001".to_string(),
                result: Ok(CommandOutput {
                    stdout: "line\n".to_string(),
                    stderr: String::new(),
                    status: RunStatus::Exited(Some(0)),
                    duration: Duration::from_millis(1),
                }),
            })
            .expect("message sends");

        app.drain_messages();

        assert_eq!(app.focus, Focus::Output);
        assert_eq!(app.output_scroll, 0);
    }

    #[test]
    fn ctrl_q_exits() {
        let mut app = app_for_tests();
        let key = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);

        assert!(app.handle_key(key));
    }
}
