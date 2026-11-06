//! Native interactive PTY broker, distinct from ACP terminal requests.
//! Bounded 64 KiB output channel preserves original backpressure and window ownership.
use anyhow::{Context, Result};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::{
    io::{Read, Write},
    path::Path,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver},
    },
};
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Color {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}
impl From<vt100::Color> for Color {
    fn from(c: vt100::Color) -> Self {
        match c {
            vt100::Color::Default => Self::Default,
            vt100::Color::Idx(i) => Self::Indexed(i),
            vt100::Color::Rgb(r, g, b) => Self::Rgb(r, g, b),
        }
    }
}
#[derive(Clone, Debug)]
pub struct Cell {
    pub text: String,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
    pub wide: bool,
    pub continuation: bool,
}
pub struct Terminal {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    process_group: crate::acp::ProcessGroupGuard,
    parser: vt100::Parser,
    output: Receiver<Vec<u8>>,
    exit: Arc<Mutex<Option<u32>>>,
    pub id: String,
    raw: std::collections::VecDeque<u8>,
    truncated: bool,
}
impl Terminal {
    pub fn spawn(cwd: &Path, cols: u16, rows: u16) -> Result<Self> {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| {
            if cfg!(windows) {
                "powershell.exe"
            } else {
                "/bin/zsh"
            }
            .into()
        });
        Self::spawn_command(&shell, &[], cwd, cols, rows)
    }
    pub fn spawn_command(
        program: &str,
        args: &[String],
        cwd: &Path,
        cols: u16,
        rows: u16,
    ) -> Result<Self> {
        Self::spawn_command_with_env(
            program,
            args,
            &std::collections::HashMap::new(),
            cwd,
            cols,
            rows,
        )
    }
    pub fn spawn_command_with_env(
        program: &str,
        args: &[String],
        env: &std::collections::HashMap<String, String>,
        cwd: &Path,
        cols: u16,
        rows: u16,
    ) -> Result<Self> {
        anyhow::ensure!(cols > 0 && rows > 0, "terminal size must be positive");
        let pair = native_pty_system().openpty(PtySize {
            cols,
            rows,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let mut cmd = CommandBuilder::new(program);
        cmd.args(args);
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .with_context(|| format!("Cannot start terminal shell {program}"))?;
        drop(pair.slave);
        let killer = child.clone_killer();
        let process_group = crate::acp::ProcessGroupGuard::new(child.process_id());
        let wait_group = process_group.clone();
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let (tx, output) = mpsc::sync_channel(16);
        let exit = Arc::new(Mutex::new(None));
        let exit_writer = exit.clone();
        std::thread::Builder::new()
            .name("backchat-pty-reader".into())
            .spawn(move || {
                let mut bytes = [0u8; 4096];
                loop {
                    match reader.read(&mut bytes) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if tx.send(bytes[..n].to_vec()).is_err() {
                                break;
                            }
                        }
                    }
                }
            })?;
        std::thread::Builder::new()
            .name("backchat-pty-wait".into())
            .spawn(move || {
                if let Ok(status) = child.wait() {
                    wait_group.kill();
                    *exit_writer.lock().unwrap() = Some(status.exit_code())
                }
            })?;
        Ok(Self {
            master: pair.master,
            writer,
            killer,
            process_group,
            parser: vt100::Parser::new(rows, cols, 10000),
            output,
            exit,
            id: format!("uiterm-{}", uuid::Uuid::new_v4()),
            raw: std::collections::VecDeque::new(),
            truncated: false,
        })
    }
    pub fn drain(&mut self) -> bool {
        let mut changed = false;
        for bytes in self.output.try_iter() {
            self.parser.process(&bytes);
            self.raw.extend(bytes);
            if self.raw.len() > 65_536 {
                self.raw.drain(..self.raw.len() - 65_536);
                self.truncated = true;
            }
            changed = true
        }
        changed
    }
    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        self.parser.set_scrollback(0);
        self.writer.write_all(data)?;
        self.writer.flush()?;
        Ok(())
    }
    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<()> {
        if cols == 0 || rows == 0 {
            return Ok(());
        }
        if self.parser.screen().size() == (rows, cols) {
            return Ok(());
        }
        self.master.resize(PtySize {
            cols,
            rows,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        self.parser.set_size(rows, cols);
        Ok(())
    }
    pub fn scroll(&mut self, delta: i32) {
        let offset = (self.parser.screen().scrollback() as i64 + delta as i64).max(0) as usize;
        self.parser.set_scrollback(offset)
    }
    pub fn output_snapshot(&self) -> serde_json::Value {
        let bytes: Vec<u8> = self.raw.iter().copied().collect();
        serde_json::json!({"output":String::from_utf8_lossy(&bytes),"exitStatus":self.exit_code().map(|code|serde_json::json!({"exitCode":code})),"truncated":self.truncated})
    }
    pub fn text(&self) -> String {
        self.parser.screen().contents()
    }
    pub fn cursor(&self) -> (u16, u16) {
        self.parser.screen().cursor_position()
    }
    pub fn title(&self) -> String {
        self.parser.screen().title().into()
    }
    pub fn size(&self) -> (u16, u16) {
        self.parser.screen().size()
    }
    pub fn exit_code(&self) -> Option<u32> {
        *self.exit.lock().unwrap()
    }
    pub fn cells(&self) -> Vec<Vec<Cell>> {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        (0..rows)
            .map(|r| {
                (0..cols)
                    .map(|c| {
                        let x = screen.cell(r, c).unwrap();
                        Cell {
                            text: x.contents(),
                            fg: x.fgcolor().into(),
                            bg: x.bgcolor().into(),
                            bold: x.bold(),
                            italic: x.italic(),
                            underline: x.underline(),
                            inverse: x.inverse(),
                            wide: x.is_wide(),
                            continuation: x.is_wide_continuation(),
                        }
                    })
                    .collect()
            })
            .collect()
    }
    pub fn kill(&mut self) -> Result<()> {
        #[cfg(unix)]
        if let Some(group) = self.master.process_group_leader().filter(|id| *id > 0) {
            // A foreground shell job can have a different process group.
            unsafe {
                libc::kill(-group, libc::SIGKILL);
            }
        }
        self.process_group.kill();
        self.killer.kill()?;
        Ok(())
    }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.kill();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    #[test]
    fn interactive_pty_unicode_color_input_and_exit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut t=Terminal::spawn_command("/bin/sh",&["-c".into(),"printf '\\033[31m你好\\033[0m\\n'; read line; printf 'received:%s\\n' \"$line\"; exit 7".into()],dir.path(),80,24)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !t.text().contains("你好") && Instant::now() < deadline {
            t.drain();
            std::thread::sleep(Duration::from_millis(10))
        }
        assert!(t.text().contains("你好"));
        assert_eq!(t.cells()[0][0].fg, Color::Indexed(1));
        assert!(t.cells()[0][0].wide);
        t.resize(100, 30)?;
        assert_eq!(t.size(), (30, 100));
        t.write("输入\n".as_bytes())?;
        while t.exit_code().is_none() && Instant::now() < deadline {
            t.drain();
            std::thread::sleep(Duration::from_millis(10))
        }
        t.drain();
        assert_eq!(t.exit_code(), Some(7));
        assert!(t.text().contains("received:输入"));
        Ok(())
    }
}
