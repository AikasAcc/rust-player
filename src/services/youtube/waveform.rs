//! A sparse seekbar populated only by audio the WebView actually played.
use super::loopback::Tap;
use crate::visualize::WAVEFORM_POINTS as N;
use std::{
    path::PathBuf,
    sync::{Arc, LazyLock, mpsc},
    time::{Duration, Instant},
};

enum Job {
    Load(PathBuf, mpsc::Sender<Vec<u8>>),
    Save(PathBuf, Arc<[u8]>),
}

// One ordered worker so replaying a video cannot race the previous save.
static CACHE: LazyLock<mpsc::Sender<Job>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("video-waveforms".into())
        .spawn(move || {
            for job in rx {
                match job {
                    Job::Load(path, reply) => {
                        let _ = reply.send(load(&path));
                    }
                    Job::Save(path, peaks) => {
                        use std::io::Write;
                        let Some(dir) = path.parent() else { continue };
                        if std::fs::create_dir_all(dir).is_err() {
                            continue;
                        }
                        let mut merged = load(&path);
                        merge(&mut merged, &peaks);
                        if let Ok(mut temp) = tempfile::NamedTempFile::new_in(dir)
                            && temp.write_all(&merged).is_ok()
                        {
                            let _ = temp.persist(path);
                        }
                    }
                }
            }
        });
    tx
});

fn load(path: &std::path::Path) -> Vec<u8> {
    use std::io::Read;
    let mut peaks = vec![0; N];
    if let Ok(mut file) = std::fs::File::open(path)
        && file.metadata().is_ok_and(|m| m.len() == N as u64)
        && file.read_exact(&mut peaks).is_err()
    {
        peaks.fill(0);
    }
    peaks
}

fn merge(dst: &mut [u8], src: &[u8]) {
    for (a, b) in dst.iter_mut().zip(src) {
        *a = (*a).max(*b);
    }
}

pub(super) struct Live {
    id: String,
    duration: Duration,
    path: PathBuf,
    loaded: mpsc::Receiver<Vec<u8>>,
    peaks: Arc<[u8]>,
    previous: Option<Duration>,
    dirty: bool,
    saved: Instant,
    visible: bool,
}
impl Live {
    pub(super) fn new(id: &str, duration: Duration, dir: PathBuf) -> Self {
        // Encode case-sensitive video IDs for case-insensitive Windows volumes.
        let key: String = id.bytes().map(|b| format!("{b:02x}")).collect();
        let path = dir.join(format!("yt1-{key}-{}.bin", duration.as_secs()));
        let (tx, loaded) = mpsc::channel();
        let _ = CACHE.send(Job::Load(path.clone(), tx));
        Self {
            id: id.into(),
            duration,
            path,
            loaded,
            peaks: vec![0; N].into(),
            previous: None,
            dirty: false,
            saved: Instant::now(),
            visible: false,
        }
    }
    pub(super) fn matches(&self, id: &str, duration: Duration) -> bool {
        self.id == id && self.duration.as_secs() == duration.as_secs()
    }
    pub(super) fn peaks(&self) -> Option<Arc<[u8]>> {
        self.visible.then(|| self.peaks.clone())
    }
    fn save(&mut self) {
        if self.dirty {
            let _ = CACHE.send(Job::Save(self.path.clone(), self.peaks.clone()));
            self.dirty = false;
            self.saved = Instant::now();
        }
    }
    pub(super) fn update(&mut self, position: Duration, tap: Option<&Tap>, volume: f32) {
        if let Ok(old) = self.loaded.try_recv() {
            merge(Arc::make_mut(&mut self.peaks), &old);
            self.visible |= old.iter().any(|&v| v > 0);
        }
        let Some(tap) = tap else {
            self.previous = None;
            self.save();
            return;
        };
        if self.previous == Some(position) {
            return;
        }
        let Some(levels) = tap.take_levels() else {
            return;
        };
        let previous = self.previous.replace(position).unwrap_or_default();
        if record(
            Arc::make_mut(&mut self.peaks),
            self.duration,
            previous,
            position,
            &levels,
            volume,
        ) {
            self.dirty = true;
            self.visible = true;
        }
        if self.saved.elapsed() >= Duration::from_secs(10) {
            self.save();
        }
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        self.save();
    }
}

fn record(
    peaks: &mut [u8],
    duration: Duration,
    previous: Duration,
    position: Duration,
    levels: &[u16],
    volume: f32,
) -> bool {
    let span = position.saturating_sub(previous);
    if span.is_zero()
        || span > Duration::from_secs(1)
        || levels.is_empty()
        || position > duration
        || volume <= 0.
    {
        return false;
    }
    let index =
        |t: Duration| (t.as_millis() * peaks.len() as u128 / duration.as_millis().max(1)) as usize;
    let start = index(previous);
    let end = index(position).max(start + 1).min(peaks.len());
    let mut changed = false;
    for (i, p) in peaks[start..end].iter_mut().enumerate() {
        let a = i * levels.len() / (end - start);
        let b = ((i + 1) * levels.len() / (end - start)).max(a + 1);
        let peak = levels[a..b].iter().copied().max().unwrap_or(0);
        let value = (peak as f32 * 255. / (32768. * volume.max(0.01))).round() as u8;
        changed |= value > *p;
        *p = (*p).max(value);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_listened_intervals_have_peaks() {
        let mut p = [0; 20];
        let mut step = |a, b| {
            record(
                &mut p,
                Duration::from_secs(5),
                Duration::from_millis(a),
                Duration::from_millis(b),
                &[8192, 16384],
                0.5,
            )
        };
        assert!(step(0, 500));
        assert!(!step(500, 4000));
        assert!(step(4000, 4500));
        assert!(!step(4500, 500));
        assert_eq!(&p[..2], &[128, 255]);
        assert_eq!(&p[2..16], &[0; 14]);
        assert_eq!(&p[16..18], &[128, 255]);
    }
    #[test]
    fn cache_survives_replay_and_separates_video_ids() {
        let dir = tempfile::tempdir().unwrap();
        let new = |id| Live::new(id, Duration::from_secs(120), dir.path().to_owned());
        let mut first = new("abcdefghijk");
        Arc::make_mut(&mut first.peaks)[42] = 175;
        first.dirty = true;
        drop(first);
        let replay = new("abcdefghijk");
        assert_eq!(
            replay.loaded.recv_timeout(Duration::from_secs(3)).unwrap()[42],
            175
        );
        let other = new("Abcdefghijk");
        assert_eq!(
            other.loaded.recv_timeout(Duration::from_secs(3)).unwrap()[42],
            0
        );
    }
}
