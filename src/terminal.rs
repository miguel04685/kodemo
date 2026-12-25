//! A deliberately small integrated terminal.
//!
//! Each command runs in its own shell process and streams output to the UI
//! through a channel, so a long build never blocks egui's render loop.

use crate::theme::ThemePalette;
use eframe::egui::{
    self, Align2, FontId, Key, Modifiers, Pos2, Rect, RichText, ScrollArea, TextEdit, Ui, Vec2,
};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Command,
    Output,
    Error,
    Info,
    Success,
}

#[derive(Clone, Debug)]
pub struct TermLine {
    pub kind: LineKind,
    pub text: String,
}

enum TermEvent {
    Line(String),
    Finished(i32),
}

pub struct Terminal {
    pub lines: Vec<TermLine>,
    pub input: String,
    pub cwd: PathBuf,
    pub running: bool,
    history: Vec<String>,
    history_index: Option<usize>,
    rx: Option<Receiver<TermEvent>>,
    has_focus: bool,
    focus_requested: bool,
    /// Eased scroll offset and its target. The wheel moves the target only;
    /// every frame steps toward it, so a notch of the wheel glides instead of
    /// jumping a whole screenful at once.
    scroll_pos: f32,
    scroll_target: f32,
    /// Follow new output until the user scrolls away from the bottom.
    follow: bool,
}

impl Terminal {
    pub fn new(cwd: PathBuf) -> Self {
        let mut terminal = Self {
            lines: Vec::new(),
            input: String::new(),
            cwd,
            running: false,
            history: Vec::new(),
            history_index: None,
            rx: None,
            has_focus: false,
            focus_requested: false,
            scroll_pos: 0.0,
            scroll_target: 0.0,
            follow: true,
        };
        terminal.info("Kodemo terminal — commands run locally in the workspace folder.");
        terminal
    }

    pub fn set_cwd(&mut self, cwd: PathBuf) {
        if self.cwd != cwd {
            self.cwd = cwd;
            self.info(&format!("Workspace: {}", self.cwd.display()));
        }
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.scroll_pos = 0.0;
        self.scroll_target = 0.0;
        self.follow = true;
    }

    pub fn info(&mut self, text: impl Into<String>) {
        self.lines.push(TermLine {
            kind: LineKind::Info,
            text: text.into(),
        });
    }

    /// Put a command in the input line and focus it, without executing it.
    /// Used by “Run in Terminal” context-menu actions so the user can review
    /// or edit the command before pressing Enter.
    pub fn insert_command(&mut self, command: impl Into<String>) {
        self.input = command.into();
        self.focus_requested = true;
    }

    pub fn run_input(&mut self) {
        let command = self.input.trim().to_owned();
        if command.is_empty() || self.running {
            return;
        }
        self.input.clear();
        self.spawn(command);
    }

    /// Run a command chosen by the IDE (the Run button or a menu action).
    /// It is echoed like typed input and shares the same output stream.
    pub fn run_command(&mut self, command: impl Into<String>) {
        if self.running {
            self.info("A command is already running. Wait for it to finish or clear the terminal.");
            return;
        }
        self.spawn(command.into());
    }

    pub fn run_script(&mut self, script: &Path, args: &[String], cwd: &Path) {
        if self.running {
            self.info("A command is already running. Wait for it to finish or clear the terminal.");
            return;
        }
        let mut process = Command::new("bash");
        process
            .args(["-c", "exec bash \"$@\" 2>&1", "kodemo-plugin"])
            .arg(script)
            .args(args)
            .current_dir(cwd);
        self.info(format!("Plugin folder: {}", cwd.display()));
        self.start_process(format!("bash {} {:?}", script.display(), args), process, false);
    }

    fn spawn(&mut self, command: String) {
        let command = command.trim().to_owned();
        if command.is_empty() {
            return;
        }
        // The shell's own exit status is the command's: no `$?`/`$status`
        // probe is appended. That probe was POSIX-only and made fish reject
        // every command line with exit code 127 before it ran anything.
        let script = format!("{command} 2>&1");
        let shell = system_shell();
        let mut process = Command::new(&shell);
        process
            .arg("-lc")
            .arg(script)
            .current_dir(&self.cwd);
        self.start_process(command, process, true);
    }

    fn start_process(&mut self, command: String, mut process: Command, remember: bool) {
        // A new command always brings the view back to the live output, even
        // when the user was reading older lines.
        self.follow = true;
        if remember {
            self.history_index = None;
            self.history.retain(|item| item != &command);
            self.history.push(command.clone());
        }
        self.lines.push(TermLine {
            kind: LineKind::Command,
            text: command,
        });
        process
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        match process.spawn() {
            Ok(mut child) => {
                let stdout = child.stdout.take();
                let (tx, rx) = channel();
                self.rx = Some(rx);
                self.running = true;
                let _ = std::thread::Builder::new()
                    .name("kodemo-terminal".to_owned())
                    .spawn(move || {
                        if let Some(stdout) = stdout {
                            let reader = BufReader::new(stdout);
                            for line in reader.lines().map_while(Result::ok) {
                                let _ = tx.send(TermEvent::Line(line));
                            }
                        }
                        let status = child.wait().map(|s| s.code().unwrap_or(1)).unwrap_or(1);
                        let _ = tx.send(TermEvent::Finished(status));
                    });
            }
            Err(err) => {
                crate::sound::play(crate::sound::Sound::Error);
                self.lines.push(TermLine {
                    kind: LineKind::Error,
                    text: format!("Could not start shell: {err}"),
                });
            }
        }
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        let mut events = Vec::new();
        if let Some(rx) = &self.rx {
            while let Ok(event) = rx.try_recv() {
                events.push(event);
            }
        }
        for event in events {
            changed = true;
            match event {
                TermEvent::Line(line) => self.lines.push(TermLine {
                    kind: LineKind::Output,
                    text: strip_ansi(&line),
                }),
                TermEvent::Finished(code) => {
                    self.running = false;
                    self.rx = None;
                    if code == 0 {
                        self.lines.push(TermLine {
                            kind: LineKind::Success,
                            text: "Process finished with exit code 0".to_owned(),
                        });
                    } else {
                        crate::sound::play(crate::sound::Sound::Error);
                        self.lines.push(TermLine {
                            kind: LineKind::Error,
                            text: format!("Process finished with exit code {code}"),
                        });
                    }
                }
            }
        }
        if self.lines.len() > 4000 {
            self.lines.drain(0..1000);
        }
        changed
    }

    pub fn show(&mut self, ui: &mut Ui, palette: &ThemePalette) {
        let input_height = 28.0;
        // During the open/close slide the panel can be shorter than the input
        // row. A 40 px floor here made the body overflow the panel and pop back
        // into place; a real zero floor keeps the layout inside the animated
        // height every frame.
        let body_height = (ui.available_height() - input_height - 4.0).max(0.0);
        let row_height = ui
            .fonts(|fonts| fonts.row_height(&FontId::monospace(12.2)))
            .max(12.0);
        let body_rect = Rect::from_min_size(
            ui.cursor().min,
            Vec2::new(ui.available_width(), body_height),
        );
        let max_offset =
            (self.lines.len() as f32 * row_height - body_height).max(0.0);

        let input_id = egui::Id::new("kodemo-terminal-input");
        let input_focused = ui.memory(|memory| memory.has_focus(input_id));
        // Wheel input moves the target, never the view directly. Ctrl/Cmd +
        // wheel is a zoom gesture, so it is left to the rest of the UI.
        let pointer = ui.ctx().pointer_hover_pos();
        let over_body = pointer.is_some_and(|pos| body_rect.contains(pos));
        let (wheel, modifiers) = ui.input(|i| (i.raw_scroll_delta.y, i.modifiers));
        if over_body && wheel != 0.0 && !modifiers.ctrl && !modifiers.command {
            self.follow = false;
            // One free-spin notch must not skip several screens at once; a
            // single frame moves at most one viewport, then the easing glides
            // the rest of the way.
            let limit = body_height.max(row_height * 4.0);
            let delta = wheel.clamp(-limit, limit);
            self.scroll_target = (self.scroll_target - delta).clamp(0.0, max_offset);
        }
        // Keyboard paging follows the focused terminal input, so PageUp and
        // PageDown scroll the output without stealing keys from the editor.
        if input_focused {
            let page = body_height.max(row_height * 4.0);
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::PageUp)) {
                self.follow = false;
                self.scroll_target = (self.scroll_target - page).clamp(0.0, max_offset);
            }
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::PageDown)) {
                self.follow = false;
                self.scroll_target = (self.scroll_target + page).clamp(0.0, max_offset);
            }
            if ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Home)) {
                self.follow = false;
                self.scroll_target = 0.0;
            }
            if ui.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::End)) {
                self.follow = true;
                self.scroll_target = max_offset;
            }
        }
        if self.follow {
            self.scroll_target = max_offset;
        }
        self.scroll_target = self.scroll_target.clamp(0.0, max_offset);
        // Frame-rate independent exponential easing: the remaining distance
        // shrinks by the same fraction per millisecond on 30 and 144 Hz.
        // It repaints on the display's own vsync instead of an 8 ms timer so
        // the glide is even and stops the moment it reaches the target.
        let dt = ui
            .input(|i| i.stable_dt)
            .clamp(0.001, 0.05) as f32;
        let step = 1.0 - (-dt * 26.0).exp();
        let gap = self.scroll_target - self.scroll_pos;
        if gap.abs() <= 0.25 {
            self.scroll_pos = self.scroll_target;
        } else {
            self.scroll_pos += gap * step;
            ui.ctx().request_repaint();
        }
        let offset = self.scroll_pos.clamp(0.0, max_offset);
        let output = ScrollArea::vertical()
            .id_salt("terminal-scroll")
            .max_height(body_height)
            .vertical_scroll_offset(offset)
            .auto_shrink([false, false])
            .show_rows(ui, row_height, self.lines.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in range {
                    let Some(line) = self.lines.get(index) else {
                        continue;
                    };
                    let color = match line.kind {
                        LineKind::Command => palette.fg,
                        LineKind::Output => palette.fg_muted,
                        LineKind::Error => palette.error,
                        LineKind::Info => palette.info,
                        LineKind::Success => palette.success,
                    };
                    let prefix = if line.kind == LineKind::Command {
                        "› "
                    } else {
                        "  "
                    };
                    // Painted rows keep a fixed height, which is what lets the
                    // scroll area lay out thousands of lines by index instead
                    // of measuring every widget on every frame.
                    let (rect, _) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), row_height),
                        egui::Sense::hover(),
                    );
                    ui.painter().text(
                        Pos2::new(rect.left() + 2.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        format!("{prefix}{}", line.text),
                        FontId::monospace(12.2),
                        color,
                    );
                }
            });
        // Honour a scrollbar drag: the built-in bar moved the area away from
        // our offset, so adopt its position instead of snapping back. This
        // also works while following the output, so the bar can be grabbed at
        // any time. Only while the button is held, otherwise the area's own
        // wheel handling would be adopted on top of the eased offset and
        // double the speed.
        let actual = output.state.offset.y;
        let dragging_bar = ui.input(|i| i.pointer.primary_down());
        if dragging_bar && (actual - self.scroll_pos).abs() > 0.5 {
            self.scroll_pos = actual;
            self.scroll_target = actual;
            self.follow = actual >= max_offset - 0.5;
        }
        if self.scroll_target >= max_offset - 0.5 {
            self.follow = true;
        }

        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let cwd = self
                .cwd
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("workspace");
            ui.label(
                RichText::new(format!("{cwd} ›"))
                    .font(FontId::monospace(12.0))
                    .color(palette.accent),
            );
            // Read Enter and the history keys before the TextEdit is built.
            // A single-line egui field consumes Enter to surrender focus, so
            // handling it afterwards made typed commands never run.
            let focused = ui.memory(|memory| memory.has_focus(input_id));
            let enter = focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            let up = focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp));
            let down = focused && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown));
            let response = ui.add(
                TextEdit::singleline(&mut self.input)
                    .id(input_id)
                    .font(FontId::monospace(12.5))
                    .desired_width(f32::INFINITY)
                    .hint_text(if self.running {
                        "Running…"
                    } else {
                        "Type a command and press Enter"
                    })
                    .margin(egui::Margin::symmetric(6, 4)),
            );
            self.has_focus = response.has_focus();
            if self.focus_requested {
                response.request_focus();
                self.focus_requested = false;
            }
            if self.running {
                ui.spinner();
            }
            if up || down {
                if !self.history.is_empty() {
                    let next = match self.history_index {
                        None if up => Some(self.history.len().saturating_sub(1)),
                        Some(index) if up => Some(index.saturating_sub(1)),
                        Some(index) if down => {
                            if index + 1 >= self.history.len() {
                                None
                            } else {
                                Some(index + 1)
                            }
                        }
                        _ => None,
                    };
                    self.history_index = next;
                    self.input = next
                        .and_then(|index| self.history.get(index).cloned())
                        .unwrap_or_default();
                }
            }
            if enter {
                self.run_input();
                response.request_focus();
            }
        });
    }

    #[allow(dead_code)]
    pub fn focused(&self) -> bool {
        self.has_focus
    }
}

/// Respect the desktop's login shell, falling back to widely available
/// POSIX shells. A configured-but-missing `$SHELL` never breaks the terminal.
fn system_shell() -> String {
    let fallback = || {
        ["bash", "zsh", "fish", "sh"]
            .into_iter()
            .find(|name| {
                std::env::var_os("PATH")
                    .map(|paths| {
                        std::env::split_paths(&paths).any(|dir| dir.join(name).is_file())
                    })
                    .unwrap_or(false)
            })
            .unwrap_or("sh")
            .to_owned()
    };
    let shell = std::env::var("SHELL").unwrap_or_default();
    if !shell.is_empty() && std::path::Path::new(&shell).is_file() {
        shell
    } else {
        fallback()
    }
}

/// Programs such as fastfetch emit SGR colour codes even with NO_COLOR. The
/// editor terminal renders plain text, so drop CSI/OSC control sequences
/// instead of showing `[38;5;...m` noise after every label.
fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\u{1b}' {
            out.push(ch);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                for next in chars.by_ref() {
                    if next == '\u{7}' {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out.replace('\r', "")
}

#[cfg(test)]
mod tests {
    use super::{strip_ansi, Terminal};

    #[test]
    fn strips_colour_and_osc_sequences() {
        assert_eq!(strip_ansi("\u{1b}[1;32mOS\u{1b}[0m: Linux"), "OS: Linux");
        assert_eq!(strip_ansi("\u{1b}]8;;https://x\u{7}link"), "link");
        assert_eq!(strip_ansi("plain\r"), "plain");
    }

    #[test]
    fn plugin_script_uses_selected_folder_and_exact_arguments() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!(
            "kodemo plugin's folder-{}-{unique}", std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        let script = root.join("plugin script.sh");
        std::fs::write(&script, "printf '%s' \"$1\" > result.txt\nprintf 'plugin error\\n' >&2\n").unwrap();
        let mut terminal = Terminal::new(std::env::temp_dir());
        terminal.run_script(&script, &["value with 'quotes'".to_owned()], &root);
        assert!(terminal.running);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while terminal.running && std::time::Instant::now() < deadline {
            terminal.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!terminal.running);
        assert_eq!(std::fs::read_to_string(root.join("result.txt")).unwrap(), "value with 'quotes'");
        assert!(terminal.lines.iter().any(|line| line.text == "plugin error"));
        assert_eq!(terminal.cwd, std::env::temp_dir());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
