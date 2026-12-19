use eframe::egui;
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Receiver {
    executable: Option<PathBuf>,
    key: String,
    link: String,
    process: Option<Child>,
    control: Option<(Child, Instant)>,
    message: String,
    endpoint: String,
}

fn uri(input: &str) -> Option<String> {
    let input = input.trim();
    let url = url::Url::parse(input).ok()?;
    let (kind, id) = if url.scheme() == "spotify" {
        url.path().split_once(':')?
    } else if url.scheme() == "https" && url.host_str() == Some("open.spotify.com") {
        let path = url.path().trim_matches('/');
        let path = if path.starts_with("intl-") {
            path.split_once('/')?.1
        } else {
            path
        };
        path.split_once('/')?
    } else {
        return None;
    };
    (matches!(kind, "track" | "album" | "playlist" | "episode")
        && id.len() == 22
        && id.bytes().all(|c| c.is_ascii_alphanumeric()))
    .then(|| format!("spotify:{kind}:{id}"))
}

fn stop(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Receiver {
    fn shutdown(&mut self) {
        if let Some((child, _)) = self.control.take() {
            stop(child);
        }
        if let Some(child) = self.process.take() {
            stop(child);
        }
    }
    fn command(&self) -> Option<Command> {
        let path = self.executable.as_ref()?;
        let mut cmd = Command::new(path);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        Some(cmd)
    }
    fn start(&mut self) -> std::io::Result<()> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
        self.endpoint = listener.local_addr()?.to_string();
        let mut cmd = self.command().ok_or(std::io::ErrorKind::NotFound)?;
        cmd.args([
            "--device-name",
            "Rust Player",
            "--ws",
            &self.endpoint,
            "--api-key",
            self.key.trim(),
        ]);
        drop(listener);
        self.process = Some(cmd.spawn()?);
        self.message =
            "Select Rust Player in Spotify Connect on your phone. Allow a few seconds for startup."
                .into();
        Ok(())
    }
    fn send(&mut self, action: &str, item: Option<String>) {
        let Some(mut cmd) = self.command() else {
            return;
        };
        cmd.args(["ctl", "--ws", &self.endpoint, action]).args(item);
        match cmd.spawn() {
            Ok(child) => {
                self.control = Some((child, Instant::now()));
                self.message.clear();
            }
            Err(_) => self.message = "Unable to launch Soloist controls.".into(),
        }
    }
    pub(super) fn poll(&mut self, ctx: &egui::Context) {
        let Some(child) = self.process.as_mut() else {
            return;
        };
        if !matches!(child.try_wait(), Ok(None)) {
            self.shutdown();
            self.message =
                "Soloist exited. Check the device key, audio output and Soloist version.".into();
            return;
        }
        if let Some((cmd, start)) = &mut self.control {
            match cmd.try_wait(){
                Ok(None) if start.elapsed()<Duration::from_secs(8)=>{ctx.request_repaint_after(Duration::from_millis(150));return;}
                Ok(Some(status)) if status.success()=>self.message="Command sent.".into(),
                _=>self.message="Command unavailable. Check Spotify Connect and your account's playback restrictions.".into()
            }
            if let Some((child, _)) = self.control.take() {
                stop(child);
            }
        }
        ctx.request_repaint_after(Duration::from_secs(2));
    }
    pub(super) fn show(&mut self, ui: &mut egui::Ui) {
        ui.heading("Spotify Connect");
        if self.process.is_some() {
            ui.horizontal(|ui| {
                ui.label("Soloist running");
                if ui.button("Stop receiver").clicked() {
                    self.shutdown();
                    self.message.clear();
                }
            });
            if self.process.is_some() {
                ui.add_enabled_ui(self.control.is_none(), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (label, cmd) in [
                            ("Previous", "prev"),
                            ("Play", "play"),
                            ("Pause", "pause"),
                            ("Next", "next"),
                        ] {
                            if ui.button(label).clicked() {
                                self.send(cmd, None);
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.link)
                                .hint_text("Spotify track, album or playlist link")
                                .desired_width(285.),
                        );
                        let item = uri(&self.link);
                        if ui
                            .add_enabled(item.is_some(), egui::Button::new("Play link"))
                            .clicked()
                        {
                            self.send("play", item);
                        }
                    });
                });
            }
        } else {
            ui.weak("Free accounts can listen after a Premium owner sets up Soloist. No desktop app needed.");
            ui.collapsing("Set up receiver",|ui|{
                ui.hyperlink_to("Download Spotify Soloist and create a device key ↗","https://developer.spotify.com/personal/documentation/soloist/tutorials/getting-started");
                ui.label("Only select the official soloist.exe. The key is passed on the command line and may be visible to local process tools. Soloist remembers the session.");
                ui.horizontal(|ui|{
                    if ui.button("Choose soloist.exe…").clicked() && let Some(path)=rfd::FileDialog::new().add_filter("Soloist",&["exe"]).pick_file(){
                        if path.file_name()==Some(std::ffi::OsStr::new("soloist.exe")){
                            self.executable=Some(path);
                            self.message.clear();
                        }else{self.executable=None;self.message="Choose soloist.exe from the extracted download.".into();}
                    }
                    if let Some(path)=&self.executable{ui.label("Selected").on_hover_text(path.display().to_string());}
                });
                ui.horizontal(|ui|{
                    ui.add(egui::TextEdit::singleline(&mut self.key).password(true).hint_text("Soloist API key"));
                    if ui.add_enabled(self.executable.is_some() && !self.key.trim().is_empty(),egui::Button::new("Start receiver")).clicked() && self.start().is_err(){
                        self.message="Cannot start Soloist. Check the extracted executable.".into();
                    }
                });
            });
        }
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
        ui.separator();
    }
}

#[cfg(test)]
mod tests {
    use super::uri;
    #[test]
    fn soloist_links_are_canonical() {
        let id = "0123456789abcdefghijAB";
        for kind in ["album", "playlist", "track", "episode"] {
            let expected = format!("spotify:{kind}:{id}");
            for link in [
                expected.clone(),
                format!("https://open.spotify.com/intl-de/{kind}/{id}?si=private"),
            ] {
                assert_eq!(uri(&link), Some(expected.clone()));
            }
        }
        for bad in [
            "--help",
            "spotify:track:short",
            "https://example.org/track/0123456789abcdefghijAB",
            "spotify:artist:0123456789abcdefghijAB",
        ] {
            assert_eq!(uri(bad), None);
        }
    }
}
