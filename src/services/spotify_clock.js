// Spotify can use a detached media element. Observe playback only in the
// top-level player document and never read media data or authentication.
(() => {
  if (window !== window.top || location.origin !== "https://open.spotify.com" || window.__rpClock) return;
  let active, ends = 0;
  const watched = new WeakSet();
  const play = HTMLMediaElement.prototype.play;
  HTMLMediaElement.prototype.play = function (...args) {
    if (!watched.has(this)) {
      watched.add(this);
      this.addEventListener("playing", () => { active = this; });
      this.addEventListener("ended", () => { if (active === this) ends++; });
    }
    return Reflect.apply(play, this, args);
  };
  window.__rpClock = () => {
    if (!active || !Number.isFinite(active.duration) || !Number.isFinite(active.currentTime)) return null;
    return { position: Math.max(0, Math.round(active.currentTime * 1000)),
      duration: Math.round(active.duration * 1000), running: !active.paused && !active.ended, ends };
  };
})();
