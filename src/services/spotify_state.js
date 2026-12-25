// Only inspect playback controls on the regular player. Never inspect sign-in forms.
((skipAds = false) => {
  if (location.origin !== "https://open.spotify.com") return null;
  // Back off once per visible rate-limit message. Do not retry every queued click.
  const limited = Array.from(document.querySelectorAll('[role="dialog"], [role="alert"]'))
    .some(el => /skipping too fast|zu schnell (?:weiter|überspr)/i.test(el.textContent));
  if (limited && !window.__rpLimited) window.__rpRetryUntil = Date.now() + 60000;
  window.__rpLimited = limited;
  const pending = window.__rpRoute;
  let settled = true;
  if (pending) {
    const heading = document.querySelector("main h1");
    settled = location.pathname.endsWith(pending.route) && !!heading &&
      (heading !== pending.previous || heading.textContent !== pending.text) &&
      performance.now() - pending.since > 250;
    if (settled) delete window.__rpRoute;
  }
  const get = id => document.querySelector('[data-testid="'+id+'"]');
  const toggle = get("control-button-playpause");
  const ready = button => !!button && !button.disabled && button.getAttribute("aria-disabled") !== "true";
  const signed = !get("login-button") && !get("signup-button") &&
    !!(get("user-widget-link") || get("user-widget-avatar") || ready(toggle));
  const media = navigator.mediaSession;
  const text = id => get(id)?.innerText?.trim().slice(0,250);
  const now=get("now-playing-widget-v2") || get("now-playing-widget") || get("now-playing-bar");
  const link=now?.querySelector('[data-testid="context-item-link"][href*="/track/"],[data-testid="context-item-info-title"] a[href*="/track/"]') || now?.querySelector('a[href*="/track/"]');
  const uri=now?.getAttribute("data-uri") || now?.querySelector("[data-testid=context-item-link]")?.getAttribute("data-uri");
  const current_id=link?.pathname?.match(/\/track\/([A-Za-z0-9]{22})/)?.[1] || uri?.match(/^spotify:track:([a-zA-Z0-9]{22})$/)?.[1] || "";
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
  // The countdown may sit beside the track widget, whose URI can lag behind.
  // Never treat a banner elsewhere on the page as an audio break.
  const adControls='[data-testid="ad-controls"],[data-testid="ad-countdown-timer"],[data-testid="context-item-info-ad-subtitle"]';
  const bar=get("now-playing-bar");
  const ad=!!(now?.querySelector(adControls) || (bar !== now && bar?.querySelector(adControls)))
    || /^spotify:ad:/i.test(uri || "")
    || (!current_id && (!!now?.querySelector('[data-testid="ad-slot"]') || [title,artist].some(t=>/^(advertisement|werbung|spotify ad)$/i.test(t))));
  // Use only an enabled ad-skip control in the player bar. Never click
  // Next, advertiser links or a generic Skip elsewhere in the document.
  if (!ad) delete window.__rpSkippedAd;
  if (ad && skipAds && !(window.__rpRetryUntil > Date.now())) {
    const buttons = (bar || now)?.querySelectorAll?.('button') || [];
    const skip = Array.from(buttons).find(b => {
      const label = (b.getAttribute("aria-label") || b.innerText || "").trim();
      return ready(b) && b.getClientRects().length > 0 &&
        (["skip-ad","ad-skip-button","skip-ad-button"].includes(b.getAttribute("data-testid")) ||
         /^(skip ads?|werbung überspringen|anzeige überspringen)$/i.test(label));
    });
    if (skip && window.__rpSkippedAd !== skip) {
      window.__rpSkippedAd = skip;
      skip.click();
    }
  }
  const control=get("volume-bar")?.querySelector('input[type="range"]');
  const volume=ready(control) ? control.valueAsNumber/(Number(control.max)||1) : undefined;
  // The main section also contains recommendations with their own play buttons.
  const primary=document.querySelector('[data-testid="action-bar-row"] [data-testid="play-button"]');
  const paused=/^(play|wiedergabe|abspielen)$/i.test(label.trim());
  const playing= !paused && (media?.playbackState === "playing" || (ready(toggle) && /^(pause|pausieren)\b/i.test(label)));
  const page_playing=ready(primary) && /^(pause|pausieren)\b/i.test(primary.getAttribute("aria-label") || "");
  const clock=window.__rpClock?.(duration);
  const notice=document.querySelector('[role="alert"], [data-testid="toast"], [data-testid="notification"]')?.innerText || "";
  const rejected=!ad && /kann dies zurzeit nicht abspielen|can[’']t play this right now|can not play this right now/i.test(notice);
  return {retry_ms:Math.max(0,(window.__rpRetryUntil||0)-Date.now()),clock,page_playing,rejected,can_seek,volume,position,duration,current_id,image,ad,can_shuffle:ready(shuffle),
    shuffle:shuffle?.getAttribute("aria-checked")==="true" || shuffle?.getAttribute("aria-pressed")==="true",
    signed,login:!!get("login-button"),title,artist,playing,toggle:ready(toggle),
    prev:ready(get("control-button-skip-back")),next:ready(get("control-button-skip-forward")),
    path:location.pathname,canStart:!ad && settled && signed && ready(primary) && primary.getClientRects().length>0};
})
