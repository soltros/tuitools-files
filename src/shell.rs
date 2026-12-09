use std::{
    env,
    io::{self, Read, Write},
    num::NonZeroU16,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
    thread,
};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
};

pub(crate) struct Shell {
    parser: Arc<Mutex<vt100::Parser>>,
    changed: Arc<AtomicBool>,
    ended: Arc<AtomicBool>,
    input: SyncSender<Vec<u8>>,
    child: Option<Box<dyn Child + Send + Sync>>,
    master: Box<dyn MasterPty + Send>,
    size: PtySize,
}

impl Shell {
    pub(crate) fn start(directory: &Path, rows: u16, cols: u16) -> io::Result<Self> {
        let rows = NonZeroU16::new(rows).unwrap_or(NonZeroU16::MIN);
        let cols = NonZeroU16::new(cols).unwrap_or(NonZeroU16::MIN);
        let size = PtySize {
            rows: rows.get(),
            cols: cols.get(),
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = native_pty_system()
            .openpty(size)
            .map_err(io::Error::other)?;
        let mut reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
        let mut writer = pair.master.take_writer().map_err(io::Error::other)?;
        let parser = Arc::new(Mutex::new(vt100::Parser::new(rows, cols, 2000)));
        let changed = Arc::new(AtomicBool::new(true));
        let ended = Arc::new(AtomicBool::new(false));
        let (input, requests) = mpsc::sync_channel::<Vec<u8>>(64);
        thread::Builder::new()
            .name("pty-input".into())
            .spawn(move || {
                while let Ok(bytes) = requests.recv() {
                    if writer.write_all(&bytes).is_err() || writer.flush().is_err() {
                        break;
                    }
                }
            })?;

        let mut command = CommandBuilder::new(
            env::var_os("SHELL")
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "/bin/sh".into()),
        );
        command.cwd(directory);
        command.env("TERM", "xterm-256color");
        let mut child = pair
            .slave
            .spawn_command(command)
            .map_err(io::Error::other)?;
        drop(pair.slave);

        let output_parser = Arc::clone(&parser);
        let output_changed = Arc::clone(&changed);
        let output_ended = Arc::clone(&ended);
        let reader_thread = thread::Builder::new()
            .name("pty-output".into())
            .spawn(move || {
                let mut buffer = [0; 4096];
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(count) => {
                            let Ok(mut parser) = output_parser.lock() else {
                                break;
                            };
                            parser.process(&buffer[..count]);
                            output_changed.store(true, Ordering::Release);
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
                output_ended.store(true, Ordering::Release);
                output_changed.store(true, Ordering::Release);
            });
        if let Err(error) = reader_thread {
            stop_child(child.as_mut());
            return Err(error);
        }
        Ok(Self {
            parser,
            changed,
            ended,
            input,
            child: Some(child),
            master: pair.master,
            size,
        })
    }

    pub(crate) fn ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    pub(crate) fn reap_if_ended(&mut self) {
        if self.ended()
            && self
                .child
                .as_mut()
                .is_some_and(|child| matches!(child.try_wait(), Ok(Some(_))))
        {
            self.child = None;
        }
    }

    pub(crate) fn take_changed(&self) -> bool {
        self.changed.swap(false, Ordering::AcqRel)
    }

    pub(crate) fn resize(&mut self, rows: u16, cols: u16) -> io::Result<()> {
        let (Some(screen_rows), Some(screen_cols)) = (NonZeroU16::new(rows), NonZeroU16::new(cols))
        else {
            return Ok(());
        };
        if (rows, cols) == (self.size.rows, self.size.cols) {
            return Ok(());
        }
        let size = PtySize {
            rows,
            cols,
            ..self.size
        };
        self.master.resize(size).map_err(io::Error::other)?;
        self.parser
            .lock()
            .map_err(|_| io::Error::other("Shell screen is unavailable"))?
            .set_size(screen_rows, screen_cols);
        self.size = size;
        Ok(())
    }

    fn send(&self, bytes: Vec<u8>) -> io::Result<()> {
        self.input.try_send(bytes).map_err(|error| match error {
            TrySendError::Full(_) => {
                io::Error::new(io::ErrorKind::WouldBlock, "Shell input queue is full")
            }
            TrySendError::Disconnected(_) => {
                io::Error::new(io::ErrorKind::BrokenPipe, "The shell has exited")
            }
        })
    }

    pub(crate) fn key(&self, key: KeyEvent) -> io::Result<()> {
        let mut parser = self
            .parser
            .lock()
            .map_err(|_| io::Error::other("Shell screen is unavailable"))?;
        let bytes = key_bytes(key, parser.screen().application_cursor());
        if let Some(bytes) = bytes {
            parser.screen_mut().set_scrollback(0);
            drop(parser);
            self.send(bytes)?;
        }
        Ok(())
    }

    pub(crate) fn paste(&self, text: &str) -> io::Result<()> {
        let mut parser = self
            .parser
            .lock()
            .map_err(|_| io::Error::other("Shell screen is unavailable"))?;
        let bracketed = parser.screen().bracketed_paste();
        parser.screen_mut().set_scrollback(0);
        drop(parser);
        let mut bytes = Vec::new();
        if bracketed {
            bytes.extend_from_slice(b"\x1b[200~");
        }
        bytes.extend(text.bytes().filter(|&byte| byte != 0x1b));
        if bracketed {
            bytes.extend_from_slice(b"\x1b[201~");
        }
        self.send(bytes)
    }

    pub(crate) fn scroll(&self, rows: isize) {
        if let Ok(mut parser) = self.parser.lock() {
            let screen = parser.screen_mut();
            screen.set_scrollback(screen.scrollback().saturating_add_signed(rows));
        }
    }

    pub(crate) fn draw(&self, frame: &mut Frame, area: Rect, focused: bool) {
        let Ok(parser) = self.parser.lock() else {
            return;
        };
        let screen = parser.screen();
        let buffer = frame.buffer_mut();
        for row in 0..area.height {
            for column in 0..area.width {
                let Some(cell) = screen.cell(row, column) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let mut style = Style::default()
                    .fg(color(cell.fgcolor()))
                    .bg(color(cell.bgcolor()));
                for (enabled, modifier) in [
                    (cell.bold(), Modifier::BOLD),
                    (cell.italic(), Modifier::ITALIC),
                    (cell.underline(), Modifier::UNDERLINED),
                    (cell.inverse(), Modifier::REVERSED),
                ] {
                    if enabled {
                        style = style.add_modifier(modifier);
                    }
                }
                let text = if cell.contents().is_empty() {
                    " "
                } else {
                    cell.contents()
                };
                buffer.set_stringn(
                    area.x + column,
                    area.y + row,
                    text,
                    usize::from(area.width - column),
                    style,
                );
            }
        }
        let (row, column) = screen.cursor_position();
        if focused
            && !self.ended()
            && !screen.hide_cursor()
            && screen.scrollback() == 0
            && row < area.height
            && column < area.width
        {
            frame.set_cursor_position((area.x + column, area.y + row));
        }
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take()
            && !matches!(child.try_wait(), Ok(Some(_)))
        {
            let _ = child.kill();
            let _ = thread::Builder::new()
                .name("pty-reap".into())
                .spawn(move || {
                    let _ = child.wait();
                });
        }
    }
}

fn stop_child(child: &mut (dyn Child + Send + Sync)) {
    if matches!(child.try_wait(), Ok(None)) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn color(color: vt100::Color) -> Color {
    match color {
        vt100::Color::Default => Color::Reset,
        vt100::Color::Idx(index) => Color::Indexed(index),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

fn key_bytes(key: KeyEvent, application_cursor: bool) -> Option<Vec<u8>> {
    let modifiers = key.modifiers;
    let control = modifiers.contains(KeyModifiers::CONTROL);
    let alt = modifiers.contains(KeyModifiers::ALT);
    let shift = modifiers.contains(KeyModifiers::SHIFT);
    let parameter = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(control);
    let mut prefix = alt;
    let body = match key.code {
        KeyCode::Char(ch) if control => {
            let ch = ch.to_ascii_uppercase();
            match ch {
                '@'..='_' => vec![ch as u8 & 0x1f],
                ' ' => vec![0],
                '?' => vec![0x7f],
                _ => return None,
            }
        }
        KeyCode::Char(ch) => ch.encode_utf8(&mut [0; 4]).as_bytes().to_vec(),
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => vec![if control { 8 } else { 127 }],
        KeyCode::Esc => vec![27],
        KeyCode::Up
        | KeyCode::Down
        | KeyCode::Right
        | KeyCode::Left
        | KeyCode::Home
        | KeyCode::End => {
            prefix = false;
            let suffix = match key.code {
                KeyCode::Up => 'A',
                KeyCode::Down => 'B',
                KeyCode::Right => 'C',
                KeyCode::Left => 'D',
                KeyCode::Home => 'H',
                KeyCode::End => 'F',
                _ => unreachable!(),
            };
            if parameter != 1 {
                format!("\x1b[1;{parameter}{suffix}").into_bytes()
            } else if application_cursor {
                format!("\x1bO{suffix}").into_bytes()
            } else {
                format!("\x1b[{suffix}").into_bytes()
            }
        }
        KeyCode::F(1..=4) => {
            prefix = false;
            let KeyCode::F(number) = key.code else {
                unreachable!()
            };
            let suffix = char::from(b'P' + number - 1);
            if parameter == 1 {
                format!("\x1bO{suffix}").into_bytes()
            } else {
                format!("\x1b[1;{parameter}{suffix}").into_bytes()
            }
        }
        code => {
            prefix = false;
            let number = match code {
                KeyCode::Insert => 2,
                KeyCode::Delete => 3,
                KeyCode::PageUp => 5,
                KeyCode::PageDown => 6,
                KeyCode::F(5) => 15,
                KeyCode::F(6) => 17,
                KeyCode::F(7) => 18,
                KeyCode::F(8) => 19,
                KeyCode::F(9) => 20,
                KeyCode::F(10) => 21,
                KeyCode::F(11) => 23,
                KeyCode::F(12) => 24,
                _ => return None,
            };
            if parameter == 1 {
                format!("\x1b[{number}~").into_bytes()
            } else {
                format!("\x1b[{number};{parameter}~").into_bytes()
            }
        }
    };
    if prefix {
        let mut bytes = vec![27];
        bytes.extend(body);
        Some(bytes)
    } else {
        Some(body)
    }
}
