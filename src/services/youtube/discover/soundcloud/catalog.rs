//! Supplement incomplete public RSS feeds from the rendered uploads list.
use super::super::{Discovery, egui};
use std::{
    collections::HashSet,
    sync::mpsc,
    time::{Duration, Instant},
};
use wry::{WebView, WebViewBuilder};

const READ: &str = r#"
(() => {
 if (location.origin !== "https://soundcloud.com") return [];
 const links = Array.from(document.querySelectorAll('a.soundTitle__title'))
   .filter(a => a.origin === location.origin)
   .slice(0, 1000).map(a => a.pathname.slice(1,360));
 window.scrollTo(0,document.documentElement.scrollHeight);
 return links;
})()
"#;

pub(in crate::services::youtube::discover) struct Job {
    view: WebView,
    response: Option<mpsc::Receiver<String>>,
    deadline: Instant,
    next: Instant,
    known: HashSet<String>,
    extra: Vec<String>,
}

fn collect(slug: &str, known: &mut HashSet<String>, extra: &mut Vec<String>, json: &str) {
    if json.len() > 512_000 {
        return;
    }
    let Ok(paths) = serde_json::from_str::<Vec<String>>(json) else {
        return;
    };
    for path in paths {
        if extra.len() >= 100 {
            break;
        }
        if let Some((user, key)) = path.split_once('/')
            && user == slug
            && !key.is_empty()
            && key.len() <= 256
            && key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
            && known.insert(path.clone())
        {
            extra.push(path);
        }
    }
}

impl Job {
    fn start(frame: &eframe::Frame, slug: &str, known: HashSet<String>) -> Option<Self> {
        let url = format!("https://soundcloud.com/{slug}/tracks");
        let allowed = url.clone();
        let view = WebViewBuilder::new()
            .with_focused(false)
            .with_visible(false)
            .with_incognito(true)
            .with_devtools(false)
            .with_navigation_handler(move |s| s == allowed || s == "about:blank")
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_download_started_handler(|_, _| false)
            .with_bounds(wry::Rect {
                position: wry::dpi::PhysicalPosition::new(-1300, 0).into(),
                size: wry::dpi::PhysicalSize::new(1200u32, 1600u32).into(),
            })
            .with_url(url)
            .build_as_child(frame)
            .ok()?;
        view.set_visible(true).ok()?;
        let now = Instant::now();
        Some(Self {
            view,
            response: None,
            deadline: now + Duration::from_secs(18),
            next: now,
            known,
            extra: Vec::new(),
        })
    }
    fn complete(&mut self, slug: &str, total: u64) -> bool {
        let now = Instant::now();
        if let Some(rx) = &self.response
            && let Ok(json) = rx.try_recv()
        {
            self.response = None;
            collect(slug, &mut self.known, &mut self.extra, &json);
        }
        if self.known.len() as u64 >= total || now >= self.deadline || self.extra.len() >= 100 {
            return true;
        }
        if now >= self.next && self.response.is_none() {
            let (tx, rx) = mpsc::channel();
            self.response = Some(rx);
            self.next = now + Duration::from_millis(450);
            if self
                .view
                .evaluate_script_with_callback(READ, move |json| {
                    let _ = tx.send(json);
                })
                .is_err()
            {
                return true;
            }
        }
        false
    }
}

impl Discovery {
    pub(in crate::services) fn sync_uploads(&mut self, frame: &eframe::Frame, ctx: &egui::Context) {
        if !self.open || !self.soundcloud || self.spotify || crate::credentials::sandboxed() {
            self.sc_job = None;
            return;
        }
        if self.pending.is_some() || self.next.is_some() {
            return;
        }
        let Some(profile) = self.sc_profile.as_mut() else {
            return;
        };
        if let Some(known) = profile.known.take() {
            self.sc_job = Job::start(frame, &profile.slug, known);
        }
        let Some(job) = self.sc_job.as_mut() else {
            return;
        };
        if !job.complete(&profile.slug, profile.count.unwrap_or_default()) {
            ctx.request_repaint_after(Duration::from_millis(250));
            return;
        }
        let paths = std::mem::take(&mut job.extra);
        self.sc_job = None;
        if !paths.is_empty() {
            self.next = Some(paths.join("\n"));
            self.load(ctx, self.section.clone(), true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supplemental_rows_are_new_public_paths_for_this_artist_only() {
        let mut known = HashSet::from(["owner/existing".to_owned()]);
        let mut extra = Vec::new();
        collect(
            "owner",
            &mut known,
            &mut extra,
            r#"["owner/existing","owner/new","owner/new","other/new","owner/../bad","owner/bad?x","owner/"]"#,
        );
        assert_eq!(extra, ["owner/new"]);
    }
}
