// Only inspect playback controls on the regular player. Never inspect sign-in forms.
(() => {
  if (location.origin !== "https://open.spotify.com") return null;
  const get = id => document.querySelector('[data-testid="'+id+'"]');
  const toggle = get("control-button-playpause");
  const ready = button => !!button && !button.disabled && button.getAttribute("aria-disabled") !== "true";
  const signed = !get("login-button") && !get("signup-button") &&
    !!(get("user-widget-link") || get("user-widget-avatar") || ready(toggle));
  const media = navigator.mediaSession;
  const text = id => get(id)?.innerText?.trim().slice(0,250);
  const now=get("now-playing-widget") || get("now-playing-bar");
  const link=now?.querySelector('[data-testid="context-item-link"][href*="/track/"],[data-testid="context-item-info-title"] a[href*="/track/"]') || now?.querySelector('a[href*="/track/"]');
  const current_id=link?.pathname?.match(/\/track\/([A-Za-z0-9]{22})/)?.[1] || "";
  const title=link?.innerText?.trim().slice(0,250) || text("context-item-info-title") || media?.metadata?.title?.slice(0,250) || "";
  const artist=text("context-item-info-artist") || now?.querySelector('[data-testid="context-item-info-subtitles"]')?.innerText?.trim().slice(0,250) || media?.metadata?.artist?.slice(0,250) || "";
  const label = toggle?.getAttribute("aria-label") || "";
  const shuffle = get("control-button-shuffle");
  const ms = id => {
    const value = text(id);
    return /^\d+(:\d\d){1,2}$/.test(value) ? value.split(":").reduce((n,v)=>60*n+Number(v),0)*1000 : 0;
  };
  const progress=get("playback-progressbar")?.querySelector("input");
  const can_seek=ready(progress) && Number(progress.max)>0;
  const duration=ms("playback-duration") || (can_seek && Number(progress.max)>10000 ? Math.round(Number(progress.max)) : 0);
  const position=duration && Number(progress?.max)>0 ?
    Math.round(duration*progress.valueAsNumber/Number(progress.max)) : ms("playback-position");
  const image=now?.querySelector('img[src*="i.scdn.co/image/"]')?.src || media?.metadata?.artwork?.at(-1)?.src || "";
  const ad=!!now?.querySelector('[data-testid="ad-slot"]') && !current_id || /^(advertisement|werbung|spotify ad)$/i.test(title) || /^(advertisement|werbung|spotify ad)$/i.test(artist);
  const volume=get("volume-bar")?.querySelector("input")?.valueAsNumber;
  // The main section also contains recommendations with their own play buttons.
  const primary=document.querySelector('[data-testid="action-bar-row"] [data-testid="play-button"]');
  const paused=/^(play|wiedergabe|abspielen)$/i.test(label.trim());
  const playing=ready(toggle) && !paused && (media?.playbackState === "playing" || /^(pause|pausieren)$/i.test(label));
  return {can_seek,volume,position,duration,current_id,image,ad,can_shuffle:ready(shuffle),
    shuffle:shuffle?.getAttribute("aria-checked")==="true" || shuffle?.getAttribute("aria-pressed")==="true",
    signed,login:!!get("login-button"),title,artist,playing,toggle:ready(toggle),
    prev:ready(get("control-button-skip-back")),next:ready(get("control-button-skip-forward")),
    path:location.pathname,canStart:signed && ready(primary) && primary.getClientRects().length>0};
})()
