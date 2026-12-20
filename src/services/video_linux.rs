//! Isolate GTK's main loop from the native eframe event loop.
//! The child receives only the public embed page and playback commands.
use eframe::egui;
use std::{
    io::{self, BufRead, Write},
    process::{Child, Command, Stdio},
    sync::mpsc,
};
pub(super) struct WebView {
    child: Child,
    target: String,
    commands: mpsc::SyncSender<String>,
    events: mpsc::Receiver<String>,
}
impl WebView {
    pub(super) fn new(
        target: &str,
        volume: u8,
        ctx: &egui::Context,
        soundcloud: bool,
    ) -> io::Result<Self> {
        let mut child = Command::new("/usr/bin/python3")
            .args([
                "-I",
                "-u",
                "-c",
                include_str!("video_linux.py"),
                &format!("{target}?volume={volume}"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let html = if soundcloud {
            include_str!("soundcloud.html")
        } else {
            include_str!("youtube.html")
        };
        let mut input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (commands, rx) = mpsc::sync_channel::<String>(32);
        std::thread::spawn(move || {
            if writeln!(input, "{}", serde_json::to_string(html).unwrap()).is_err() {
                return;
            }
            for command in rx {
                if writeln!(input, "{command}").is_err() {
                    break;
                }
            }
        });
        let (tx, events) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for line in io::BufReader::new(output).lines().map_while(Result::ok) {
                if line.len() < 128 {
                    if tx.send(line).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            }
            drop(tx);
            ctx.request_repaint();
        });
        Ok(Self {
            child,
            target: target.to_owned(),
            commands,
            events,
        })
    }
    pub(super) fn poll(&mut self) -> Result<Option<String>, &'static str> {
        match self.events.try_recv() {
            Ok(line) => Ok(Some(line)),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(_) => Err(
                "Media window closed. Playback requires Python 3, PyGObject, GTK 3 and WebKitGTK 4.1.",
            ),
        }
    }
    pub(super) fn evaluate_script(&self, command: &str) -> Result<(), mpsc::TrySendError<String>> {
        self.commands.try_send(command.to_owned())
    }
    pub(super) fn url(&self) -> io::Result<&str> {
        Ok(&self.target)
    }
}
impl Drop for WebView {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
