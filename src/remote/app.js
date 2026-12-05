"use strict";
const $ = (id) => document.getElementById(id);
let state = {};
let seeking = false;
let loaded = 0;

function time(seconds) {
  if (seconds == null) return "–";
  seconds = Math.floor(seconds);
  const s = String(seconds % 60).padStart(2, "0");
  const m = Math.floor(seconds / 60);
  return m >= 60 ? `${Math.floor(m / 60)}:${String(m % 60).padStart(2, "0")}:${s}` : `${m}:${s}`;
}

async function api(path, body) {
  const options = body === undefined ? { method: "GET" } : {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: body === null ? "" : JSON.stringify(body),
  };
  const response = await fetch("/api/" + path, options);
  if (response.status === 401) { location.reload(); return null; }
  const value = await response.json();
  if (!response.ok) throw new Error(value.error || response.statusText);
  return value;
}

function report(error) { $("error").textContent = error ? String(error.message || error) : ""; }

async function refresh() {
  try {
    const next = await api("state");
    if (!next) return;
    state = next;
    $("title").textContent = state.title || (state.state === "stopped" ? "Stopped" : "–");
    $("sub").textContent = [state.artist, state.album].filter(Boolean).join(" · ");
    $("toggle").textContent = state.state === "playing" ? "⏸" : "▶";
    $("position").textContent = time(state.position);
    $("length").textContent = time(state.length);
    if (!seeking) {
      $("seek").max = Math.floor(state.length || 0);
      $("seek").value = Math.floor(state.position || 0);
    }
    if (document.activeElement !== $("volume")) $("volume").value = Math.round(state.volume * 100);
    $("mute").textContent = state.muted ? "🔇" : "🔊";
    for (const item of $("tracks").children) {
      item.classList.toggle("playing", Number($("playlists").value) === state.playlist && Number(item.dataset.index) === state.index);
    }
    report();
  } catch (error) { report(error); }
}

function command(path, body) {
  return () => api(path, body ?? null).then(refresh).catch(report);
}

async function loadPlaylists() {
  const lists = await api("playlists");
  if (!lists) return;
  const select = $("playlists");
  select.replaceChildren(...lists.map((list) => {
    const option = document.createElement("option");
    option.value = list.index;
    option.textContent = `${list.name} (${list.tracks})`;
    return option;
  }));
  if (state.playlist != null) select.value = state.playlist;
  await loadTracks(true);
}

async function loadTracks(fresh) {
  const list = Number($("playlists").value);
  if (Number.isNaN(list)) return;
  if (fresh) { $("tracks").replaceChildren(); loaded = 0; }
  const page = await api(`playlists/${list}/tracks?offset=${loaded}&limit=200`);
  if (!page) return;
  for (const track of page.tracks) {
    const item = document.createElement("li");
    item.dataset.index = track.index;
    const name = document.createElement("span");
    name.textContent = track.artist ? `${track.title} — ${track.artist}` : track.title;
    const length = document.createElement("span");
    length.className = "length";
    length.textContent = time(track.length);
    item.append(name, length);
    item.addEventListener("click", command(`playlists/${list}/tracks/${track.index}/play`));
    $("tracks").append(item);
  }
  loaded += page.tracks.length;
  $("more").hidden = loaded >= page.total;
}

$("previous").addEventListener("click", command("previous"));
$("toggle").addEventListener("click", command("toggle"));
$("stop").addEventListener("click", command("stop"));
$("next").addEventListener("click", command("next"));
$("mute").addEventListener("click", () => command("volume", { muted: !state.muted })());
$("volume").addEventListener("input", (event) => api("volume", { volume: event.target.value / 100 }).catch(report));
$("seek").addEventListener("input", () => { seeking = true; });
$("seek").addEventListener("change", (event) => {
  seeking = false;
  command("seek", { position: Number(event.target.value) })();
});
$("playlists").addEventListener("change", () => loadTracks(true).catch(report));
$("more").addEventListener("click", () => loadTracks(false).catch(report));

refresh().then(loadPlaylists).catch(report);
setInterval(refresh, 1000);
