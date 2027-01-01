//! The console as an application: it takes the whole terminal, keeps the
//! conversation above and the input line below, and leaves the terminal as
//! it found it. It only shows and collects: what a line means is decided by
//! the console, which talks to it through two channels.

use crate::commands::{self, Menu};
use crossterm::event::{Event, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};
use futures_util::StreamExt;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Clear;
use ratatui::{DefaultTerminal, Frame};
use serge_code_core::i18n::Lang;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use unicode_width::UnicodeWidthChar;

/// Marks the kind of a line of the conversation: this character, then a letter.
pub const TAG: char = '\u{1}';
/// Detail of the work, kept quiet.
pub const DIM: &str = "\u{1}d";
pub const ERROR: &str = "\u{1}e";
/// What the user wrote.
pub const USER: &str = "\u{1}u";
/// A line to notice: a token, an address.
pub const KEY: &str = "\u{1}k";
/// The title of something the console says.
pub const TITLE: &str = "\u{1}t";
/// What the console says itself: plain text.
pub const NOTE: &str = "\u{1}n";
/// A line of the help, in two columns.
pub const HELP: &str = "\u{1}h";

// One theme, quiet: greys, and one warm colour for what matters.
const TEXT: Color = Color::Indexed(252);
const GREY: Color = Color::Indexed(245);
const FAINT: Color = Color::Indexed(240);
const LINE: Color = Color::Indexed(238);
const ACCENT: Color = Color::Indexed(215);
const RED: Color = Color::Indexed(203);
const GREEN: Color = Color::Indexed(114);
const CODE: Color = Color::Indexed(180);
const PANEL: Color = Color::Indexed(235);
const CHOSEN: Color = Color::Indexed(237);

/// What the console tells the screen.
pub enum ToUi {
    Lines(Vec<String>),
    /// The text being written by the model, not yet ended by a line break.
    Partial(String),
    Status(Box<Status>),
    /// A question of the console itself, or none any more.
    Ask(Option<Dialog>),
    Skills(Vec<(String, String)>),
    /// Puts a text in the clipboard of the terminal.
    Copy(String),
    /// A fresh conversation: another session was opened.
    Clear,
}

#[derive(Clone, Default, PartialEq)]
pub struct Status {
    pub version: String,
    pub folder: PathBuf,
    /// Where `@` paths start: the folder, or this machine's when the service is remote.
    pub base: PathBuf,
    pub session: Option<String>,
    pub model: String,
    pub plan: bool,
    pub working: bool,
    pub queued: usize,
    pub cost: String,
    pub host: Option<String>,
    pub connected: bool,
    /// A question waits for the user: from the model, or to authorize a folder.
    pub question: Option<Question>,
    /// How far the command that runs right now is, by the tests it counts.
    pub progress: Option<String>,
    /// What another session has to tell: shown at the top until it is read.
    pub notice: Option<String>,
}

#[derive(Clone, PartialEq)]
pub struct Question {
    pub text: String,
    /// The answers the model suggests; none at all for an authorization, answered by yes or no.
    pub options: Option<Vec<String>>,
}

#[derive(Clone, PartialEq)]
pub enum Dialog {
    /// Yes or no; "no" is what Enter and Escape mean.
    Confirm { title: String, detail: Vec<String> },
    /// A value to type in the input line; empty is allowed. `secret` hides what is typed.
    Text { title: String, detail: Vec<String>, secret: bool },
    /// One line to choose: a label and what it is.
    Pick { title: String, items: Vec<(String, String)> },
    /// Several lines to choose, some already ticked.
    Choose { title: String, items: Vec<(String, String)>, ticked: Vec<bool> },
}

pub enum Answer {
    Yes,
    No,
    Text(String),
    Picked(usize),
    Chosen(Vec<usize>),
    Cancelled,
}

/// What a click on the screen means, by where it lands.
#[derive(Clone, Copy)]
enum Click {
    Menu(usize),
    DialogItem(usize),
    Confirm(bool),
    /// One of the answers a model suggests.
    Suggestion(usize),
    Allow(bool),
}

/// What the screen tells the console.
pub enum FromUi {
    Line(String),
    Answer(Answer),
    Interrupt,
    Quit,
}

#[derive(Default)]
struct Editor {
    text: String,
    cursor: usize,
    history: Vec<String>,
    /// Position in the history while going through it, and what was being typed.
    recalled: Option<(usize, String)>,
}

impl Editor {
    fn insert(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }

    fn left(&self) -> usize {
        self.text[..self.cursor].char_indices().next_back().map(|(at, _)| at).unwrap_or(0)
    }

    fn right(&self) -> usize {
        self.text[self.cursor..].chars().next().map(|c| self.cursor + c.len_utf8()).unwrap_or(self.cursor)
    }

    fn word_left(&self) -> usize {
        let before = &self.text[..self.cursor];
        let trimmed = before.trim_end();
        trimmed.rfind(char::is_whitespace).map(|at| at + 1).unwrap_or(0)
    }

    fn word_right(&self) -> usize {
        let after = &self.text[self.cursor..];
        let skipped = after.len() - after.trim_start().len();
        after[skipped..].find(char::is_whitespace).map(|at| self.cursor + skipped + at).unwrap_or(self.text.len())
    }

    fn take(&mut self) -> String {
        self.cursor = 0;
        self.recalled = None;
        let text = std::mem::take(&mut self.text);
        if !text.trim().is_empty() && self.history.last() != Some(&text) {
            self.history.push(text.clone());
        }
        text
    }

    fn set(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
    }

    fn recall(&mut self, older: bool) {
        if self.history.is_empty() {
            return;
        }
        let (at, typed) = self.recalled.take().unwrap_or((self.history.len(), self.text.clone()));
        let next = if older { at.saturating_sub(1) } else { (at + 1).min(self.history.len()) };
        if next == self.history.len() {
            self.set(typed);
        } else {
            self.set(self.history[next].clone());
            self.recalled = Some((next, typed));
        }
    }
}

/// A line of the conversation without its mark, for a terminal that prints it as it is.
pub fn plain(line: &str) -> &str {
    match line.strip_prefix(TAG) {
        Some(rest) => &rest[rest.chars().next().map(char::len_utf8).unwrap_or(0)..],
        None => line,
    }
}

type Styled = Vec<(String, Style)>;

/// One line of the conversation as it is drawn: its pieces, and how far the
/// rows that continue it are pushed to the right.
fn styled(raw: &str, in_code: &mut bool) -> (Styled, usize) {
    let dim = Style::new().fg(GREY);
    if let Some(rest) = raw.strip_prefix(TAG) {
        let (kind, text) = rest.split_at(rest.chars().next().map(char::len_utf8).unwrap_or(0));
        let indent = text.len() - text.trim_start().len();
        return match kind {
            "e" => (vec![(text.to_string(), Style::new().fg(RED))], indent),
            "u" => (vec![("▌ ".to_string(), Style::new().fg(ACCENT)), (text.to_string(), Style::new().fg(Color::Indexed(255)).add_modifier(Modifier::BOLD))], 2),
            "k" => (vec![(text.to_string(), Style::new().fg(ACCENT).add_modifier(Modifier::BOLD))], indent),
            "t" => (vec![(text.to_string(), Style::new().fg(TEXT).add_modifier(Modifier::BOLD))], indent),
            "n" => (vec![(text.to_string(), Style::new().fg(TEXT))], indent + 2),
            // A line of the help: what to type, then what it does, kept in two columns.
            "h" => {
                let lead = text.len() - text.trim_start().len();
                match text[lead..].find("  ") {
                    Some(at) => {
                        let (left, right) = text.split_at(lead + at);
                        let column = left.chars().count() + right.len() - right.trim_start().len();
                        (vec![(left.to_string(), Style::new().fg(TEXT)), (right.to_string(), Style::new().fg(GREY))], column)
                    }
                    None => (vec![(text.to_string(), Style::new().fg(TEXT))], lead),
                }
            }
            // The lines of a diff: added, removed, where.
            "+" => (vec![(text.to_string(), Style::new().fg(GREEN))], 0),
            "-" => (vec![(text.to_string(), Style::new().fg(RED))], 0),
            "@" => (vec![(text.to_string(), Style::new().fg(ACCENT))], 0),
            "c" => (vec![(text.to_string(), Style::new().fg(CODE))], 0),
            _ => (marks(text, dim), indent + 2),
        };
    }
    // What the model wrote: Markdown, shown as text that reads well.
    let trimmed = raw.trim_start();
    if trimmed.starts_with("```") {
        *in_code = !*in_code;
        return (vec![(raw.to_string(), Style::new().fg(FAINT))], 0);
    }
    if *in_code {
        return (vec![(format!("  {raw}"), Style::new().fg(CODE))], 2);
    }
    let indent = raw.len() - trimmed.len();
    if let Some(title) = trimmed.strip_prefix('#') {
        let title = title.trim_start_matches('#').trim();
        return (vec![(title.to_string(), Style::new().fg(Color::Indexed(255)).add_modifier(Modifier::BOLD))], 0);
    }
    let hanging = if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
        indent + 2
    } else {
        let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
        if digits > 0 && trimmed[digits..].starts_with(". ") { indent + digits + 2 } else { indent }
    };
    (inline(raw, Style::new().fg(TEXT)), hanging)
}

/// The quiet lines of the work keep one accent: their leading mark.
fn marks(text: &str, style: Style) -> Styled {
    let trimmed = text.trim_start();
    let lead = &text[..text.len() - trimmed.len()];
    for (mark, colour) in [("✓", GREEN), ("✗", RED), ("◆", ACCENT), ("▶", ACCENT), ("■", FAINT)] {
        if let Some(rest) = trimmed.strip_prefix(mark) {
            return vec![(format!("{lead}{mark}"), Style::new().fg(colour)), (rest.to_string(), style)];
        }
    }
    vec![(text.to_string(), style)]
}

/// `code` and **bold** inside a line of text.
fn inline(text: &str, base: Style) -> Styled {
    let mut pieces = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let code = rest.find('`');
        let bold = rest.find("**");
        let (at, mark, style) = match (code, bold) {
            (Some(c), Some(b)) if b < c => (b, "**", base.add_modifier(Modifier::BOLD).fg(Color::Indexed(255))),
            (Some(c), _) => (c, "`", Style::new().fg(CODE)),
            (None, Some(b)) => (b, "**", base.add_modifier(Modifier::BOLD).fg(Color::Indexed(255))),
            (None, None) => break,
        };
        let after = &rest[at + mark.len()..];
        let Some(end) = after.find(mark) else { break };
        if at > 0 {
            pieces.push((rest[..at].to_string(), base));
        }
        pieces.push((after[..end].to_string(), style));
        rest = &after[end + mark.len()..];
    }
    if !rest.is_empty() {
        pieces.push((rest.to_string(), base));
    }
    pieces
}

/// Cuts a styled line into rows of at most `width` cells, at spaces when it
/// can; the rows after the first start `hanging` cells in.
fn wrap(pieces: &Styled, width: usize, hanging: usize) -> Vec<Styled> {
    let width = width.max(8);
    let hanging = hanging.min(width / 2);
    let cells: Vec<(char, Style)> = pieces.iter().flat_map(|(text, style)| text.chars().map(move |c| (c, *style))).collect();
    let mut rows: Vec<Vec<(char, Style)>> = Vec::new();
    let mut row: Vec<(char, Style)> = Vec::new();
    let mut used = 0usize;
    let mut last_space: Option<usize> = None;
    for (c, style) in cells {
        let w = c.width().unwrap_or(0);
        if used + w > width && !row.is_empty() {
            // A space that does not fit ends the row and is not carried over;
            // otherwise the row breaks after its last space, when it has one.
            let rest = match last_space {
                Some(at) if c != ' ' => row.split_off(at + 1),
                _ => Vec::new(),
            };
            rows.push(std::mem::take(&mut row));
            row = std::iter::repeat_n((' ', Style::new()), hanging).collect();
            row.extend(rest);
            used = row.iter().map(|(c, _)| c.width().unwrap_or(0)).sum();
            last_space = None;
            if c == ' ' {
                continue;
            }
        }
        if c == ' ' {
            last_space = Some(row.len());
        }
        row.push((c, style));
        used += w;
    }
    rows.push(row);
    rows.into_iter()
        .map(|row| {
            let mut out: Styled = Vec::new();
            for (c, style) in row {
                match out.last_mut() {
                    Some((text, last)) if *last == style => text.push(c),
                    _ => out.push((c.to_string(), style)),
                }
            }
            out
        })
        .collect()
}

fn line_of(row: &Styled) -> Line<'static> {
    Line::from(row.iter().map(|(text, style)| Span::styled(text.clone(), *style)).collect::<Vec<_>>())
}

fn width_of(text: &str) -> usize {
    text.chars().map(|c| c.width().unwrap_or(0)).sum()
}

fn clip(text: &str, width: usize) -> String {
    if width_of(text) <= width {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w + 1 > width {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    out
}

pub struct Tui {
    lang: Lang,
    terminal: Option<DefaultTerminal>,
    mouse: bool,
    lines: Vec<String>,
    partial: String,
    /// The conversation cut into rows for the current width.
    rows: Vec<Styled>,
    rows_for: (usize, u16),
    in_code: bool,
    /// Who spoke last: 1 the console and the work, 2 the model, 0 nobody yet.
    voice: u8,
    /// Rows hidden below the window: 0 follows the conversation.
    scroll: usize,
    editor: Editor,
    menu: Menu,
    chosen: Option<usize>,
    /// Escape closed the menu: it stays closed until the line changes.
    dismissed: bool,
    dialog: Option<Dialog>,
    dialog_at: usize,
    skills: Vec<(String, String)>,
    status: Status,
    since: Option<Instant>,
    tick: usize,
    /// Ctrl-C pressed once on an empty line: again leaves.
    leaving: Option<Instant>,
    transcript_height: usize,
    /// Where a click does something, as last drawn.
    clicks: Vec<(Rect, Click)>,
    /// The answer chosen among the suggestions of a question, or the yes/no of an authorization.
    answer_at: Option<usize>,
    /// The lines ticked in a choice of several.
    ticked: Vec<bool>,
}

impl Tui {
    pub fn start(lang: Lang, mouse: bool) -> std::io::Result<Self> {
        let terminal = ratatui::try_init()?;
        crossterm::execute!(std::io::stdout(), crossterm::event::EnableBracketedPaste)?;
        if mouse {
            crossterm::execute!(std::io::stdout(), crossterm::event::EnableMouseCapture)?;
        }
        Ok(Self {
            lang,
            terminal: Some(terminal),
            mouse,
            lines: Vec::new(),
            partial: String::new(),
            rows: Vec::new(),
            rows_for: (0, 0),
            in_code: false,
            voice: 0,
            scroll: 0,
            editor: Editor::default(),
            menu: Menu::default(),
            chosen: None,
            dismissed: false,
            dialog: None,
            dialog_at: 0,
            skills: Vec::new(),
            status: Status::default(),
            since: None,
            tick: 0,
            leaving: None,
            transcript_height: 0,
            clicks: Vec::new(),
            answer_at: None,
            ticked: Vec::new(),
        })
    }

    /// Gives the terminal back as it was.
    pub fn stop(&mut self) {
        if self.mouse {
            let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableMouseCapture);
        }
        let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableBracketedPaste);
        ratatui::restore();
    }

    fn say(&self, fr: &'static str, en: &'static str) -> &'static str {
        commands::pick(self.lang, (fr, en))
    }

    fn apply(&mut self, message: ToUi) {
        match message {
            ToUi::Lines(lines) => self.lines.extend(lines),
            ToUi::Partial(text) => self.partial = text,
            ToUi::Status(status) => {
                if status.working && !self.status.working {
                    self.since = Some(Instant::now());
                }
                if !status.working {
                    self.since = None;
                }
                if status.question != self.status.question {
                    self.answer_at = None;
                }
                self.status = *status;
                self.refresh_menu();
            }
            ToUi::Ask(dialog) => {
                self.ticked = match &dialog {
                    Some(Dialog::Choose { ticked, .. }) => ticked.clone(),
                    _ => Vec::new(),
                };
                self.dialog = dialog;
                self.dialog_at = 0;
            }
            ToUi::Skills(skills) => self.skills = skills,
            ToUi::Copy(text) => {
                use base64::Engine;
                use std::io::Write;
                // OSC 52: the terminal puts the text in the clipboard, even through SSH.
                let encoded = base64::engine::general_purpose::STANDARD.encode(text);
                let _ = write!(std::io::stdout(), "\x1b]52;c;{encoded}\x07");
                let _ = std::io::stdout().flush();
            }
            ToUi::Clear => {
                self.lines.clear();
                self.partial.clear();
                self.rows.clear();
                self.rows_for = (0, 0);
                self.in_code = false;
                self.voice = 0;
                self.scroll = 0;
            }
        }
    }

    fn refresh_menu(&mut self) {
        let before = self.menu.choices.len();
        self.menu = if self.dialog.is_some() { Menu::default() } else { commands::menu(self.lang, &self.skills, &self.editor.text[..self.editor.cursor], &self.status.base) };
        // The list of commands and of files comes with its first line chosen;
        // what follows a command does not: Enter then sends the line as typed.
        let top = self.menu.from == 0 || self.editor.text[self.menu.from..].starts_with('@');
        self.chosen = match self.chosen {
            Some(at) if at < self.menu.choices.len() && before == self.menu.choices.len() => Some(at),
            _ if top && !self.menu.choices.is_empty() => Some(0),
            _ => None,
        };
    }

    fn edited(&mut self) {
        self.dismissed = false;
        self.editor.recalled = None;
        self.refresh_menu();
    }

    fn menu_open(&self) -> bool {
        !self.dismissed && !self.menu.choices.is_empty() && self.dialog.is_none()
    }

    /// Puts the chosen line of the menu in place of the word being typed.
    /// Returns true when the line is then complete and can be sent.
    fn accept(&mut self) -> bool {
        let Some(choice) = self.chosen.and_then(|at| self.menu.choices.get(at)).cloned() else {
            return false;
        };
        let typed = self.editor.text[self.menu.from..self.editor.cursor].to_string();
        let whole = typed == choice.insert.trim_end();
        self.editor.text.replace_range(self.menu.from..self.editor.cursor, &choice.insert);
        self.editor.cursor = self.menu.from + choice.insert.len();
        let command = self.menu.from == 0 && choice.insert.starts_with('/');
        // A command that takes nothing is sent at once; one already typed in full too.
        let nothing_more = command && commands::find(choice.insert.trim().trim_start_matches('/')).map(|c| c.usage.is_empty()).unwrap_or(false);
        self.edited();
        (command && whole) || nothing_more
    }

    fn submit(&mut self, out: &UnboundedSender<FromUi>) {
        let text = self.editor.take();
        self.scroll = 0;
        self.edited();
        if let Some(Dialog::Text { secret, .. }) = self.dialog {
            if secret {
                self.editor.history.retain(|kept| kept != &text);
            }
            let _ = out.send(FromUi::Answer(Answer::Text(text.trim().to_string())));
            return;
        }
        if text.trim().is_empty() {
            return;
        }
        // Several commands pasted at once are several commands.
        let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if lines.len() > 1 && lines.iter().all(|l| l.starts_with('/')) {
            for line in lines {
                let _ = out.send(FromUi::Line(line.to_string()));
            }
        } else {
            let _ = out.send(FromUi::Line(text.trim_end().to_string()));
        }
    }

    fn key(&mut self, key: KeyEvent, out: &UnboundedSender<FromUi>) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        if !(ctrl && key.code == KeyCode::Char('c')) {
            self.leaving = None;
        }
        // A question of the console comes first.
        match self.dialog.clone() {
            Some(Dialog::Confirm { .. }) => {
                let answer = match key.code {
                    KeyCode::Char('y' | 'Y' | 'o' | 'O') => Some(Answer::Yes),
                    KeyCode::Char('n' | 'N') | KeyCode::Esc => Some(Answer::No),
                    KeyCode::Char('c') if ctrl => Some(Answer::No),
                    KeyCode::Left | KeyCode::Right | KeyCode::Tab => {
                        self.dialog_at = 1 - self.dialog_at.min(1);
                        None
                    }
                    KeyCode::Enter => Some(if self.dialog_at == 1 { Answer::Yes } else { Answer::No }),
                    _ => None,
                };
                if let Some(answer) = answer {
                    let _ = out.send(FromUi::Answer(answer));
                }
                return;
            }
            Some(Dialog::Choose { items, .. }) => {
                match key.code {
                    KeyCode::Up => self.dialog_at = self.dialog_at.checked_sub(1).unwrap_or(items.len().saturating_sub(1)),
                    KeyCode::Down | KeyCode::Tab => self.dialog_at = (self.dialog_at + 1) % items.len().max(1),
                    KeyCode::Char(' ') => {
                        if let Some(tick) = self.ticked.get_mut(self.dialog_at) {
                            *tick = !*tick;
                        }
                    }
                    KeyCode::Char('a') => {
                        let all = self.ticked.iter().all(|t| *t);
                        self.ticked.iter_mut().for_each(|t| *t = !all);
                    }
                    KeyCode::Enter => {
                        let chosen = self.ticked.iter().enumerate().filter(|(_, t)| **t).map(|(at, _)| at).collect();
                        let _ = out.send(FromUi::Answer(Answer::Chosen(chosen)));
                    }
                    KeyCode::Esc => {
                        let _ = out.send(FromUi::Answer(Answer::Cancelled));
                    }
                    KeyCode::Char('c') if ctrl => {
                        let _ = out.send(FromUi::Answer(Answer::Cancelled));
                    }
                    _ => {}
                }
                return;
            }
            Some(Dialog::Pick { items, .. }) => {
                match key.code {
                    KeyCode::Up => self.dialog_at = self.dialog_at.checked_sub(1).unwrap_or(items.len().saturating_sub(1)),
                    KeyCode::Down | KeyCode::Tab => self.dialog_at = (self.dialog_at + 1) % items.len().max(1),
                    KeyCode::Enter => {
                        let _ = out.send(FromUi::Answer(Answer::Picked(self.dialog_at)));
                    }
                    KeyCode::Esc => {
                        let _ = out.send(FromUi::Answer(Answer::Cancelled));
                    }
                    KeyCode::Char('c') if ctrl => {
                        let _ = out.send(FromUi::Answer(Answer::Cancelled));
                    }
                    KeyCode::Char(digit) if digit.is_ascii_digit() && digit != '0' => {
                        let at = digit as usize - '1' as usize;
                        if at < items.len() {
                            let _ = out.send(FromUi::Answer(Answer::Picked(at)));
                        }
                    }
                    _ => {}
                }
                return;
            }
            Some(Dialog::Text { .. }) if key.code == KeyCode::Esc || (ctrl && key.code == KeyCode::Char('c')) => {
                self.editor.set(String::new());
                let _ = out.send(FromUi::Answer(Answer::Cancelled));
                return;
            }
            _ => {}
        }
        // A question of the session: its answers are chosen with the arrows
        // while nothing is being typed; typing answers in one's own words.
        if let (Some(question), true, false) = (self.status.question.clone(), self.editor.text.is_empty(), self.menu_open()) {
            let count = question.options.as_ref().map(Vec::len).unwrap_or(2);
            let authorization = question.options.is_none();
            match key.code {
                KeyCode::Up | KeyCode::Left if count > 0 => {
                    self.answer_at = Some(self.answer_at.map(|at| at.checked_sub(1).unwrap_or(count - 1)).unwrap_or(count - 1));
                    return;
                }
                KeyCode::Down | KeyCode::Right | KeyCode::Tab if count > 0 => {
                    self.answer_at = Some(self.answer_at.map(|at| (at + 1) % count).unwrap_or(0));
                    return;
                }
                KeyCode::Enter if self.answer_at.is_some() => {
                    self.answer(self.answer_at.unwrap_or(0), out);
                    return;
                }
                KeyCode::Char('y' | 'Y' | 'o' | 'O') if authorization => {
                    self.answer(0, out);
                    return;
                }
                KeyCode::Char('n' | 'N') if authorization => {
                    self.answer(1, out);
                    return;
                }
                _ => {}
            }
        }
        let page = self.transcript_height.saturating_sub(2).max(1);
        match key.code {
            KeyCode::Char('c') if ctrl => {
                if !self.editor.text.is_empty() {
                    self.editor.set(String::new());
                    self.edited();
                } else if self.status.working {
                    let _ = out.send(FromUi::Interrupt);
                } else if self.leaving.map(|at| at.elapsed() < Duration::from_secs(2)).unwrap_or(false) {
                    let _ = out.send(FromUi::Quit);
                } else {
                    self.leaving = Some(Instant::now());
                }
            }
            KeyCode::Char('d') if ctrl && self.editor.text.is_empty() => {
                let _ = out.send(FromUi::Quit);
            }
            KeyCode::Esc => {
                if self.menu_open() {
                    self.dismissed = true;
                } else if self.status.working {
                    let _ = out.send(FromUi::Interrupt);
                }
            }
            KeyCode::Enter if alt || shift => {
                self.editor.insert("\n");
                self.edited();
            }
            KeyCode::Char('j') if ctrl => {
                self.editor.insert("\n");
                self.edited();
            }
            KeyCode::Enter => {
                if self.menu_open() && self.chosen.is_some() {
                    if self.accept() {
                        self.submit(out);
                    }
                } else {
                    self.submit(out);
                }
            }
            KeyCode::Tab => {
                if self.menu_open() {
                    if self.chosen.is_none() {
                        self.chosen = Some(0);
                    }
                    self.accept();
                }
            }
            KeyCode::Up if shift => self.scroll += 1,
            KeyCode::Down if shift => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::Up => {
                if self.menu_open() {
                    let count = self.menu.choices.len();
                    self.chosen = Some(self.chosen.map(|at| at.checked_sub(1).unwrap_or(count - 1)).unwrap_or(count - 1));
                } else if self.editor.text[..self.editor.cursor].contains('\n') {
                    self.vertical(false);
                } else {
                    self.editor.recall(true);
                    self.refresh_menu();
                    self.dismissed = true;
                }
            }
            KeyCode::Down => {
                if self.menu_open() {
                    let count = self.menu.choices.len();
                    self.chosen = Some(self.chosen.map(|at| (at + 1) % count).unwrap_or(0));
                } else if self.editor.text[self.editor.cursor..].contains('\n') {
                    self.vertical(true);
                } else {
                    self.editor.recall(false);
                    self.refresh_menu();
                    self.dismissed = true;
                }
            }
            KeyCode::PageUp => self.scroll += page,
            KeyCode::PageDown => self.scroll = self.scroll.saturating_sub(page),
            KeyCode::Left if ctrl || alt => self.editor.cursor = self.editor.word_left(),
            KeyCode::Right if ctrl || alt => self.editor.cursor = self.editor.word_right(),
            KeyCode::Left => self.editor.cursor = self.editor.left(),
            KeyCode::Right => self.editor.cursor = self.editor.right(),
            KeyCode::Home => self.editor.cursor = self.editor.text[..self.editor.cursor].rfind('\n').map(|at| at + 1).unwrap_or(0),
            KeyCode::End => self.editor.cursor = self.editor.text[self.editor.cursor..].find('\n').map(|at| self.editor.cursor + at).unwrap_or(self.editor.text.len()),
            KeyCode::Char('a') if ctrl => self.editor.cursor = 0,
            KeyCode::Char('e') if ctrl => self.editor.cursor = self.editor.text.len(),
            KeyCode::Char('u') if ctrl => {
                self.editor.text.replace_range(..self.editor.cursor, "");
                self.editor.cursor = 0;
                self.edited();
            }
            KeyCode::Char('w') if ctrl => {
                let from = self.editor.word_left();
                self.editor.text.replace_range(from..self.editor.cursor, "");
                self.editor.cursor = from;
                self.edited();
            }
            KeyCode::Backspace => {
                let from = if ctrl || alt { self.editor.word_left() } else { self.editor.left() };
                self.editor.text.replace_range(from..self.editor.cursor, "");
                self.editor.cursor = from;
                self.edited();
            }
            KeyCode::Delete => {
                let to = self.editor.right();
                self.editor.text.replace_range(self.editor.cursor..to, "");
                self.edited();
            }
            KeyCode::Char(c) if !ctrl => {
                let mut bytes = [0u8; 4];
                self.editor.insert(c.encode_utf8(&mut bytes));
                self.edited();
            }
            _ => {}
        }
        if matches!(key.code, KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End) {
            self.refresh_menu();
        }
    }

    /// Sends the answer chosen for the question that waits: a suggestion of
    /// the model, or yes (0) or no (1) for an authorization.
    fn answer(&mut self, at: usize, out: &UnboundedSender<FromUi>) {
        let Some(question) = self.status.question.clone() else { return };
        let line = match &question.options {
            Some(options) => options.get(at).cloned(),
            None => Some(if at == 0 { "y" } else { "n" }.to_string()),
        };
        if let Some(line) = line {
            self.answer_at = None;
            let _ = out.send(FromUi::Line(line));
        }
    }

    /// What a click does, where it landed.
    fn click(&mut self, column: u16, row: u16, out: &UnboundedSender<FromUi>) {
        let hit = self.clicks.iter().find(|(area, _)| column >= area.x && column < area.x + area.width && row >= area.y && row < area.y + area.height).map(|(_, click)| *click);
        match hit {
            Some(Click::Menu(at)) => {
                self.chosen = Some(at);
                if self.accept() {
                    self.submit(out);
                }
            }
            Some(Click::DialogItem(at)) => match &self.dialog {
                Some(Dialog::Choose { .. }) => {
                    self.dialog_at = at;
                    if let Some(tick) = self.ticked.get_mut(at) {
                        *tick = !*tick;
                    }
                }
                _ => {
                    let _ = out.send(FromUi::Answer(Answer::Picked(at)));
                }
            },
            Some(Click::Confirm(yes)) => {
                let _ = out.send(FromUi::Answer(if yes { Answer::Yes } else { Answer::No }));
            }
            Some(Click::Suggestion(at)) => self.answer(at, out),
            Some(Click::Allow(yes)) => self.answer(if yes { 0 } else { 1 }, out),
            None => {}
        }
    }

    /// Moves the cursor one line up or down inside a message of several lines.
    fn vertical(&mut self, down: bool) {
        let text = &self.editor.text;
        let start = text[..self.editor.cursor].rfind('\n').map(|at| at + 1).unwrap_or(0);
        let column = text[start..self.editor.cursor].chars().count();
        let target = if down {
            match text[self.editor.cursor..].find('\n') {
                Some(at) => self.editor.cursor + at + 1,
                None => return,
            }
        } else {
            match start.checked_sub(1) {
                Some(end) => text[..end].rfind('\n').map(|at| at + 1).unwrap_or(0),
                None => return,
            }
        };
        let line_end = text[target..].find('\n').map(|at| target + at).unwrap_or(text.len());
        self.editor.cursor = text[target..line_end].char_indices().nth(column).map(|(at, _)| target + at).unwrap_or(line_end);
    }

    fn event(&mut self, event: Event, out: &UnboundedSender<FromUi>) {
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.key(key, out),
            Event::Paste(text) => {
                let text = text.replace("\r\n", "\n").replace('\r', "\n");
                // The path of an image, pasted alone, attaches the image.
                let text = crate::console::pasted_images(&text).unwrap_or(text);
                self.editor.insert(&text);
                self.edited();
            }
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::ScrollUp => self.scroll += 3,
                MouseEventKind::ScrollDown => self.scroll = self.scroll.saturating_sub(3),
                MouseEventKind::Down(crossterm::event::MouseButton::Left) => self.click(mouse.column, mouse.row, out),
                _ => {}
            },
            _ => {}
        }
    }

    /// Brings the rows up to date with the lines received and the width.
    fn layout(&mut self, width: u16) {
        if self.rows_for.1 != width {
            self.rows.clear();
            self.rows_for = (0, width);
            self.in_code = false;
            self.voice = 0;
        }
        let before = self.rows.len();
        while self.rows_for.0 < self.lines.len() {
            // What the model says and the detail of its work are two voices: a
            // blank row sets them apart, in both directions.
            let line = &self.lines[self.rows_for.0];
            let voice = if line.is_empty() { self.voice } else if line.starts_with(TAG) { 1 } else { 2 };
            if voice != self.voice && self.voice != 0 && !self.rows.last().map(|row| row.iter().all(|(text, _)| text.trim().is_empty())).unwrap_or(true) {
                self.rows.push(Vec::new());
            }
            self.voice = if line.is_empty() { 0 } else { voice };
            let (pieces, hanging) = styled(&self.lines[self.rows_for.0], &mut self.in_code);
            self.rows.extend(wrap(&pieces, width as usize, hanging));
            self.rows_for.0 += 1;
        }
        // Reading further up stays where it is while the conversation grows.
        if self.scroll > 0 {
            self.scroll += self.rows.len() - before;
        }
    }

    fn draw(&mut self) -> std::io::Result<()> {
        let width = match &self.terminal {
            Some(terminal) => terminal.size()?.width.saturating_sub(2).max(10),
            None => return Ok(()),
        };
        self.layout(width);
        let mut height = 0usize;
        // The terminal is lent out for the time of the picture: drawing reads the rest of the screen's state.
        let Some(mut terminal) = self.terminal.take() else { return Ok(()) };
        let drawn = terminal.draw(|frame| height = self.render(frame)).map(|_| ());
        self.terminal = Some(terminal);
        self.transcript_height = height;
        drawn
    }

    /// Draws everything; returns the height left to the conversation.
    fn render(&mut self, frame: &mut Frame) -> usize {
        let area = frame.area();
        let width = area.width as usize;
        let inner = area.width.saturating_sub(2);
        let buffer = frame.buffer_mut();
        buffer.set_style(area, Style::new().fg(TEXT));

        // The input line, cut into rows.
        let prompt_width = 2usize;
        let field = (inner as usize).saturating_sub(prompt_width).max(4);
        let placeholder = match (&self.dialog, &self.status.question) {
            (Some(Dialog::Text { .. }), _) => self.say("Écris ta réponse, Entrée valide, Échap annule", "Type your answer, Enter confirms, Esc cancels"),
            (_, Some(Question { options: Some(options), .. })) if !options.is_empty() => self.say("Choisis une réponse ci-dessus, ou écris la tienne", "Choose an answer above, or type your own"),
            (_, Some(Question { options: Some(_), .. })) => self.say("Écris ta réponse", "Type your answer"),
            (_, Some(Question { options: None, .. })) => self.say("Choisis ci-dessus : y autorise ce dossier, n refuse", "Choose above: y authorizes this folder, n refuses"),
            _ if self.status.working => self.say("Écris la suite : elle partira quand le travail en cours finit", "Type what comes next: it starts when the work in progress ends"),
            _ => self.say("Écris un message · / pour les commandes · @ pour joindre un fichier", "Type a message · / for commands · @ to attach a file"),
        };
        let (input_rows, cursor_row, cursor_col) = input_rows(&self.editor.text, self.editor.cursor, field);
        let shown = input_rows.len().min(8);
        let first = (cursor_row + 1).saturating_sub(shown);

        // What sits between the conversation and the input.
        let menu_height = if self.menu_open() { self.menu.choices.len().min(8) + 1 } else { 0 };
        // What a question says is cut into rows like the rest: nothing is lost at the edge.
        let detail_rows: Vec<String> = match &self.dialog {
            Some(Dialog::Confirm { detail, .. }) | Some(Dialog::Text { detail, .. }) => detail
                .iter()
                .flat_map(|line| wrap(&vec![(line.clone(), Style::new())], (inner as usize).saturating_sub(2), 0))
                .map(|row| row.iter().map(|(text, _)| text.as_str()).collect::<String>())
                .collect(),
            _ => Vec::new(),
        };
        let dialog_height = match &self.dialog {
            Some(Dialog::Confirm { .. }) => detail_rows.len() + 4,
            Some(Dialog::Text { .. }) => detail_rows.len() + 2,
            Some(Dialog::Pick { items, .. }) | Some(Dialog::Choose { items, .. }) => items.len().min(10) + 3,
            None => 0,
        };
        // The question of the session, with its answers to choose from.
        let question = self.status.question.clone().filter(|_| self.dialog.is_none());
        let question_rows: Vec<String> = match &question {
            Some(question) => wrap(&vec![(question.text.clone(), Style::new())], (inner as usize).saturating_sub(2), 0).into_iter().take(6).map(|row| row.iter().map(|(text, _)| text.as_str()).collect::<String>()).collect(),
            None => Vec::new(),
        };
        let question_height = match &question {
            Some(Question { options: Some(options), .. }) => question_rows.len() + options.len().min(9) + 2,
            Some(Question { options: None, .. }) => question_rows.len() + 4,
            None => 0,
        };
        // The question has its own panel: no line repeats that it waits.
        let busy = (self.status.working && question.is_none()) || (self.status.question.is_some() && question.is_none()) || !self.status.connected || self.scroll > 0;
        let menu_height = if question_height > 0 && (area.height as usize) < 24 + menu_height { 0 } else { menu_height };
        let fixed = 1 + usize::from(busy) + menu_height + dialog_height + question_height + shown + 2 + 2;
        self.clicks.clear();
        let transcript = (area.height as usize).saturating_sub(fixed).max(1);
        let mut y = area.y;

        // Header: what this is and where it works.
        let folder = home_short(&self.status.folder);
        let mut header = vec![Span::styled(" Serge Code ", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)), Span::styled(format!("{} ", self.status.version), Style::new().fg(FAINT)), Span::styled(clip(&folder, width.saturating_sub(22 + self.status.version.len() + self.status.host.as_ref().map(|h| h.len() + 4).unwrap_or(0))), Style::new().fg(GREY))];
        if let Some(host) = &self.status.host {
            header.push(Span::styled(format!("  ⇄ {host}"), Style::new().fg(GREY)));
        }
        buffer.set_line(area.x, y, &Line::from(header), area.width);
        // What another session has to tell, at the right of the header.
        if let Some(notice) = &self.status.notice {
            let note = format!(" ● {} ", clip(notice, width.saturating_sub(16)));
            let x = area.x + area.width.saturating_sub(width_of(&note) as u16);
            buffer.set_line(x, y, &Line::styled(note, Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)), area.width);
        }
        y += 1;

        // The conversation.
        let mut rows: Vec<Styled> = Vec::new();
        if !self.partial.is_empty() {
            let mut in_code = self.in_code;
            let (pieces, hanging) = styled(&self.partial, &mut in_code);
            rows = wrap(&pieces, inner as usize, hanging);
        }
        let total = self.rows.len() + rows.len();
        self.scroll = self.scroll.min(total.saturating_sub(transcript));
        let end = total - self.scroll;
        let start = end.saturating_sub(transcript);
        // A short conversation sits at the bottom, next to the input.
        let blank = transcript - (end - start);
        for (offset, index) in (start..end).enumerate() {
            let row = if index < self.rows.len() { &self.rows[index] } else { &rows[index - self.rows.len()] };
            buffer.set_line(area.x + 1, y + (blank + offset) as u16, &line_of(row), inner);
        }
        if total == 0 {
            let welcome = self.say("Rien encore. Dis ce que tu veux faire, ou tape / pour voir les commandes.", "Nothing yet. Say what you want done, or type / to see the commands.");
            buffer.set_line(area.x + 1, y + transcript as u16 - 1, &Line::styled(welcome, Style::new().fg(FAINT)), inner);
        }
        y += transcript as u16;

        // What is going on right now.
        if busy {
            let spinner = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"][self.tick % 10];
            let line = if !self.status.connected {
                Line::from(vec![Span::styled(format!(" {spinner} "), Style::new().fg(RED)), Span::styled(self.say("Connexion perdue, reconnexion en cours…", "Connection lost, reconnecting…"), Style::new().fg(GREY))])
            } else if self.status.question.is_some() && question.is_none() {
                Line::from(vec![Span::styled(" ? ", Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)), Span::styled(self.say("Une question attend ta réponse", "A question is waiting for your answer"), Style::new().fg(TEXT))])
            } else if self.status.working && question.is_none() {
                let seconds = self.since.map(|at| at.elapsed().as_secs()).unwrap_or(0);
                Line::from(vec![
                    Span::styled(format!(" {spinner} "), Style::new().fg(ACCENT)),
                    Span::styled(self.status.progress.clone().map(|progress| clip(&progress, width.saturating_sub(40))).unwrap_or_else(|| self.say("Au travail", "Working").to_string()), Style::new().fg(TEXT)),
                    Span::styled(format!(" · {seconds} s · "), Style::new().fg(GREY)),
                    Span::styled(self.say("Échap pour interrompre", "Esc to interrupt"), Style::new().fg(FAINT)),
                ])
            } else {
                Line::default()
            };
            buffer.set_line(area.x, y, &line, area.width);
            if self.scroll > 0 {
                let note = format!("↓ {} {} ", self.scroll, self.say("lignes plus bas · PgSuiv", "rows below · PgDn"));
                let x = area.x + area.width.saturating_sub(width_of(&note) as u16);
                buffer.set_line(x, y, &Line::styled(note, Style::new().fg(FAINT)), area.width);
            }
            y += 1;
        }

        // The menu, or a question of the console.
        if menu_height > 0 {
            let count = self.menu.choices.len();
            let window = menu_height - 1;
            let top = self.chosen.map(|at| (at + 1).saturating_sub(window)).unwrap_or(0);
            let label_width = self.menu.choices.iter().map(|c| width_of(&c.label)).max().unwrap_or(0).min(32).min(width / 2);
            for (offset, choice) in self.menu.choices.iter().enumerate().skip(top).take(window) {
                let row = Rect::new(area.x, y + (offset - top) as u16, area.width, 1);
                self.clicks.push((row, Click::Menu(offset)));
                let chosen = self.chosen == Some(offset);
                let background = if chosen { CHOSEN } else { PANEL };
                buffer.set_style(row, Style::new().bg(background));
                let label = clip(&choice.label, label_width);
                let pad = " ".repeat(label_width - width_of(&label));
                let line = Line::from(vec![
                    Span::styled(if chosen { " › " } else { "   " }, Style::new().fg(ACCENT).bg(background)),
                    Span::styled(format!("{label}{pad}  "), Style::new().fg(if chosen { Color::Indexed(255) } else { TEXT }).bg(background)),
                    Span::styled(clip(&choice.about, width.saturating_sub(label_width + 6)), Style::new().fg(GREY).bg(background)),
                ]);
                buffer.set_line(area.x, row.y, &line, area.width);
            }
            let keys = format!("   {}/{}  ↑↓ {}  Tab {}  Échap {}", self.chosen.map(|c| c + 1).unwrap_or(0), count, self.say("choisir", "choose"), self.say("compléter", "complete"), self.say("fermer", "close"));
            let keys = if self.lang == Lang::En { keys.replace("Échap", "Esc") } else { keys };
            let row = Rect::new(area.x, y + window as u16, area.width, 1);
            buffer.set_style(row, Style::new().bg(PANEL));
            buffer.set_line(area.x, row.y, &Line::styled(keys, Style::new().fg(FAINT).bg(PANEL)), area.width);
            y += menu_height as u16;
        }
        if let Some(dialog) = self.dialog.clone() {
            let panel = Rect::new(area.x, y, area.width, dialog_height as u16);
            ratatui::widgets::Widget::render(Clear, panel, buffer);
            buffer.set_style(panel, Style::new().bg(PANEL));
            let on = Style::new().bg(PANEL);
            let mut row = y;
            let title = match &dialog {
                Dialog::Confirm { title, .. } | Dialog::Text { title, .. } | Dialog::Pick { title, .. } | Dialog::Choose { title, .. } => title.clone(),
            };
            row += 1;
            buffer.set_line(area.x + 2, row - 1, &Line::styled(title, on.fg(Color::Indexed(255)).add_modifier(Modifier::BOLD)), inner);
            for line in &detail_rows {
                buffer.set_line(area.x + 2, row, &Line::styled(line.clone(), on.fg(GREY)), inner);
                row += 1;
            }
            match &dialog {
                Dialog::Confirm { .. } => {
                    row += 1;
                    let (no, yes) = (self.say("Non", "No"), self.say("Oui", "Yes"));
                    let button = |label: &str, chosen: bool| Span::styled(format!("  {label}  "), if chosen { Style::new().fg(Color::Indexed(232)).bg(ACCENT).add_modifier(Modifier::BOLD) } else { Style::new().fg(TEXT).bg(CHOSEN) });
                    let line = Line::from(vec![button(no, self.dialog_at != 1), Span::styled("  ", on), button(yes, self.dialog_at == 1), Span::styled(self.say("     y oui · n non · ←→ puis Entrée", "     y yes · n no · ←→ then Enter"), on.fg(FAINT))]);
                    buffer.set_line(area.x + 2, row, &line, inner);
                    let (no_width, yes_width) = (width_of(no) as u16 + 4, width_of(yes) as u16 + 4);
                    self.clicks.push((Rect::new(area.x + 2, row, no_width, 1), Click::Confirm(false)));
                    self.clicks.push((Rect::new(area.x + 4 + no_width, row, yes_width, 1), Click::Confirm(true)));
                }
                Dialog::Text { .. } => {}
                Dialog::Pick { items, .. } | Dialog::Choose { items, .. } => {
                    let several = matches!(dialog, Dialog::Choose { .. });
                    let window = items.len().min(10);
                    let top = (self.dialog_at + 1).saturating_sub(window);
                    let label_width = items.iter().map(|(label, _)| width_of(label)).max().unwrap_or(0).min(width * 2 / 3);
                    for (offset, (label, about)) in items.iter().enumerate().skip(top).take(window) {
                        let chosen = self.dialog_at == offset;
                        let background = if chosen { CHOSEN } else { PANEL };
                        buffer.set_style(Rect::new(area.x, row, area.width, 1), Style::new().bg(background));
                        self.clicks.push((Rect::new(area.x, row, area.width, 1), Click::DialogItem(offset)));
                        let label = clip(label, label_width);
                        let pad = " ".repeat(label_width - width_of(&label));
                        let ticked = self.ticked.get(offset).copied().unwrap_or(false);
                        let lead = match (several, ticked, chosen) {
                            (true, true, _) => " ■ ",
                            (true, false, _) => " □ ",
                            (false, _, true) => " › ",
                            (false, _, false) => "   ",
                        };
                        let line = Line::from(vec![
                            Span::styled(lead, Style::new().fg(ACCENT).bg(background)),
                            Span::styled(format!("{label}{pad}  "), Style::new().fg(if chosen { Color::Indexed(255) } else { TEXT }).bg(background)),
                            Span::styled(clip(about, width.saturating_sub(label_width + 6)), Style::new().fg(GREY).bg(background)),
                        ]);
                        buffer.set_line(area.x, row, &line, area.width);
                        row += 1;
                    }
                    let keys = if several { self.say("↑↓ · Espace coche · a tout · Entrée valider · Échap annuler", "↑↓ · Space ticks · a all · Enter confirm · Esc cancel") } else { self.say("↑↓ choisir · Entrée valider · Échap annuler · clic", "↑↓ choose · Enter confirm · Esc cancel · click") };
                    buffer.set_line(area.x + 3, row, &Line::styled(keys, on.fg(FAINT)), inner);
                }
            }
            y += dialog_height as u16;
        }
        if let Some(question) = &question {
            let panel = Rect::new(area.x, y, area.width, question_height as u16);
            ratatui::widgets::Widget::render(Clear, panel, buffer);
            buffer.set_style(panel, Style::new().bg(PANEL));
            let on = Style::new().bg(PANEL);
            let mut row = y;
            for (index, line) in question_rows.iter().enumerate() {
                let lead = if index == 0 { Span::styled("? ", on.fg(ACCENT).add_modifier(Modifier::BOLD)) } else { Span::styled("  ", on) };
                buffer.set_line(area.x + 1, row, &Line::from(vec![lead, Span::styled(line.clone(), on.fg(Color::Indexed(255)).add_modifier(Modifier::BOLD))]), inner);
                row += 1;
            }
            match &question.options {
                Some(options) => {
                    for (offset, option) in options.iter().enumerate().take(9) {
                        let chosen = self.answer_at == Some(offset);
                        let background = if chosen { CHOSEN } else { PANEL };
                        let line_area = Rect::new(area.x, row, area.width, 1);
                        buffer.set_style(line_area, Style::new().bg(background));
                        self.clicks.push((line_area, Click::Suggestion(offset)));
                        let line = Line::from(vec![
                            Span::styled(if chosen { " › " } else { "   " }, Style::new().fg(ACCENT).bg(background)),
                            Span::styled(clip(option, width.saturating_sub(5)), Style::new().fg(if chosen { Color::Indexed(255) } else { TEXT }).bg(background)),
                        ]);
                        buffer.set_line(area.x, row, &line, area.width);
                        row += 1;
                    }
                    let keys = if options.is_empty() { self.say("Écris ta réponse ci-dessous", "Type your answer below") } else { self.say("↑↓ puis Entrée, ou clic · ou écris ta propre réponse ci-dessous", "↑↓ then Enter, or click · or type your own answer below") };
                    row += 1;
                    buffer.set_line(area.x + 3, row, &Line::styled(keys, on.fg(FAINT)), inner);
                }
                None => {
                    row += 1;
                    let (yes, no) = (self.say("Autoriser ce dossier", "Authorize this folder"), self.say("Refuser", "Refuse"));
                    let button = |label: &str, chosen: bool| Span::styled(format!("  {label}  "), if chosen { Style::new().fg(Color::Indexed(232)).bg(ACCENT).add_modifier(Modifier::BOLD) } else { Style::new().fg(TEXT).bg(CHOSEN) });
                    let line = Line::from(vec![button(yes, self.answer_at == Some(0)), Span::styled("  ", on), button(no, self.answer_at == Some(1))]);
                    buffer.set_line(area.x + 2, row, &line, inner);
                    let (yes_width, no_width) = (width_of(yes) as u16 + 4, width_of(no) as u16 + 4);
                    self.clicks.push((Rect::new(area.x + 2, row, yes_width, 1), Click::Allow(true)));
                    self.clicks.push((Rect::new(area.x + 4 + yes_width, row, no_width, 1), Click::Allow(false)));
                    row += 2;
                    buffer.set_line(area.x + 3, row - 1, &Line::styled(self.say("y oui · n non · ←→ puis Entrée · clic", "y yes · n no · ←→ then Enter · click"), on.fg(FAINT)), inner);
                }
            }
            y += question_height as u16;
        }

        // The input, between two rules.
        let rule = "─".repeat(width);
        buffer.set_line(area.x, y, &Line::styled(rule.clone(), Style::new().fg(LINE)), area.width);
        y += 1;
        if self.editor.text.is_empty() {
            buffer.set_line(area.x + 1, y, &Line::from(vec![Span::styled("› ", Style::new().fg(ACCENT)), Span::styled(clip(placeholder, field), Style::new().fg(FAINT))]), inner);
        } else {
            for (offset, row) in input_rows.iter().enumerate().skip(first).take(shown) {
                let lead = if offset == 0 { "› " } else { "  " };
                let command = self.editor.text.starts_with('/') && !self.editor.text.contains('\n');
                let style = if command { Style::new().fg(ACCENT) } else { Style::new().fg(Color::Indexed(255)) };
                // A key being typed is never shown.
                let secret = matches!(self.dialog, Some(Dialog::Text { secret: true, .. }));
                let shown_row = if secret { "•".repeat(row.chars().count()) } else { row.clone() };
                buffer.set_line(area.x + 1, y + (offset - first) as u16, &Line::from(vec![Span::styled(lead, Style::new().fg(ACCENT)), Span::styled(shown_row, style)]), inner);
            }
        }
        frame.set_cursor_position((area.x + 1 + (prompt_width + cursor_col) as u16, y + (cursor_row - first) as u16));
        let buffer = frame.buffer_mut();
        y += shown as u16;
        buffer.set_line(area.x, y, &Line::styled(rule, Style::new().fg(LINE)), area.width);
        y += 1;

        // Under the input: what the command being typed takes, or a word of help.
        let hint = if self.leaving.is_some() {
            self.say("Ctrl-C encore une fois pour quitter", "Ctrl-C again to leave").to_string()
        } else {
            commands::hint(self.lang, &self.editor.text).unwrap_or_default()
        };
        buffer.set_line(area.x + 1, y, &Line::styled(clip(&hint, inner as usize), Style::new().fg(GREY)), inner);
        y += 1;

        // The state of the session, always there.
        let mode = if self.status.plan { Span::styled(" plan ", Style::new().fg(Color::Indexed(232)).bg(ACCENT)) } else { Span::styled(" auto ", Style::new().fg(TEXT).bg(CHOSEN)) };
        let mut left = vec![Span::raw(" "), mode, Span::styled(format!("  {}", self.status.model), Style::new().fg(GREY))];
        if self.status.queued > 0 {
            left.push(Span::styled(format!("  ⏸ {} {}", self.status.queued, self.say("en attente · /go", "queued · /go")), Style::new().fg(ACCENT)));
        }
        buffer.set_line(area.x, y, &Line::from(left), area.width);
        let session = self.status.session.clone().unwrap_or_else(|| self.say("nouvelle session", "new session").to_string());
        let right = format!("{} · {} ", self.status.cost, session);
        let x = area.x + area.width.saturating_sub(width_of(&right) as u16);
        buffer.set_line(x, y, &Line::styled(right, Style::new().fg(FAINT)), area.width);
        transcript
    }

    /// Runs the screen until the console closes its channel or asks to stop.
    pub async fn run(mut self, mut from_console: UnboundedReceiver<ToUi>, to_console: UnboundedSender<FromUi>) {
        let mut events = EventStream::new();
        let mut clock = tokio::time::interval(Duration::from_millis(120));
        loop {
            if self.draw().is_err() {
                break;
            }
            tokio::select! {
                message = from_console.recv() => match message {
                    Some(message) => {
                        self.apply(message);
                        // Whatever else is ready comes in the same picture.
                        while let Ok(message) = from_console.try_recv() {
                            self.apply(message);
                        }
                    }
                    None => break,
                },
                event = events.next() => match event {
                    Some(Ok(event)) => self.event(event, &to_console),
                    Some(Err(_)) | None => {
                        let _ = to_console.send(FromUi::Quit);
                        break;
                    }
                },
                _ = clock.tick() => {
                    // Only what moves needs a new picture.
                    if !(self.status.working || !self.status.connected || self.leaving.is_some()) {
                        continue;
                    }
                    self.tick += 1;
                    if self.leaving.map(|at| at.elapsed() >= Duration::from_secs(2)).unwrap_or(false) {
                        self.leaving = None;
                    }
                }
            }
        }
        self.stop();
    }
}

/// The input cut into rows of `width` cells; where the cursor is.
fn input_rows(text: &str, cursor: usize, width: usize) -> (Vec<String>, usize, usize) {
    let mut rows = vec![String::new()];
    let (mut used, mut cursor_row, mut cursor_col) = (0usize, 0usize, 0usize);
    for (at, c) in text.char_indices() {
        if at == cursor {
            (cursor_row, cursor_col) = (rows.len() - 1, used);
        }
        if c == '\n' {
            rows.push(String::new());
            used = 0;
            continue;
        }
        let w = c.width().unwrap_or(0);
        if used + w > width {
            rows.push(String::new());
            used = 0;
            if at == cursor {
                (cursor_row, cursor_col) = (rows.len() - 1, 0);
            }
        }
        rows.last_mut().unwrap().push(c);
        used += w;
    }
    if cursor >= text.len() {
        (cursor_row, cursor_col) = (rows.len() - 1, used);
    }
    (rows, cursor_row, cursor_col)
}

fn home_short(path: &std::path::Path) -> String {
    let shown = path.display().to_string();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && shown.starts_with(&home) => format!("~{}", &shown[home.len()..]),
        _ => shown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(rows: &[Styled]) -> Vec<String> {
        rows.iter().map(|row| row.iter().map(|(t, _)| t.as_str()).collect()).collect()
    }

    #[test]
    fn long_lines_break_at_spaces_and_keep_their_indent() {
        let (pieces, hanging) = styled("- one two three four five six", &mut false);
        assert_eq!(hanging, 2);
        assert_eq!(text(&wrap(&pieces, 12, hanging)), vec!["- one two ", "  three four", "  five six"]);
        // A word longer than the row is cut rather than lost.
        assert_eq!(text(&wrap(&vec![("abcdefghijkl".into(), Style::new())], 8, 0)), vec!["abcdefgh", "ijkl"]);
    }

    #[test]
    fn markdown_reads_as_text() {
        let mut in_code = false;
        let (pieces, _) = styled("Use `cargo test` and **check**.", &mut in_code);
        assert_eq!(pieces.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), vec!["Use ", "cargo test", " and ", "check", "."]);
        let (title, _) = styled("## The plan", &mut in_code);
        assert_eq!(title[0].0, "The plan");
        styled("```rust", &mut in_code);
        assert!(in_code);
        let (code, _) = styled("let a = `b`;", &mut in_code);
        assert_eq!(code[0].0, "  let a = `b`;");
        styled("```", &mut in_code);
        assert!(!in_code);
    }

    #[test]
    fn the_input_wraps_and_knows_where_the_cursor_is() {
        let (rows, row, col) = input_rows("hello world\nsecond", 14, 8);
        assert_eq!(rows, vec!["hello wo", "rld", "second"]);
        assert_eq!((row, col), (2, 2));
        let (_, row, col) = input_rows("abc", 3, 8);
        assert_eq!((row, col), (0, 3));
    }

    #[test]
    fn the_editor_moves_by_words_and_recalls_what_was_sent() {
        let mut editor = Editor::default();
        editor.insert("first message");
        assert_eq!(editor.word_left(), 6);
        assert_eq!(editor.take(), "first message");
        editor.insert("dra");
        editor.recall(true);
        assert_eq!(editor.text, "first message");
        editor.recall(false);
        assert_eq!(editor.text, "dra");
    }
}
