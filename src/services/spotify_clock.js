// Spotify can use a detached media element. Observe playback only in the
// top-level player document and never read media data or authentication.
(() => {
  if (window !== window.top || location.origin !== "https://open.spotify.com" || window.__rpClock) return;
  let active, previous, selected, ends = 0;
  const watched = new WeakSet();
  const play = HTMLMediaElement.prototype.play;
  HTMLMediaElement.prototype.play = function (...args) {
    if (!watched.has(this)) {
      watched.add(this);
      this.addEventListener("playing", () => {
        // A looping Canvas clip can start just after the track and fire
        // another playing event on every loop. Keep the song clock.
        if (this.loop && this.tagName === "VIDEO") return;
        if (active !== this) {
          previous = active;
          active = this;
        }
      });
      this.addEventListener("ended", () => { if ((selected || active) === this) ends++; });
    }
    return Reflect.apply(play, this, args);
  };
  window.__rpClock = expectedMs => {
    const matches = el => el && Number.isFinite(el.duration) && Math.abs(el.duration * 1000 - expectedMs) <= 1800;
    const running = el => el && !el.paused && !el.ended;
    const source = expectedMs > 0 && !matches(active) && matches(previous) && running(previous)
      ? previous : active;
    if (!source || !Number.isFinite(source.duration) || !Number.isFinite(source.currentTime)) return null;
    selected = source;
    return { position: Math.max(0, Math.round(source.currentTime * 1000)),
      duration: Math.round(source.duration * 1000), running: running(source), ends };
  };
})();
