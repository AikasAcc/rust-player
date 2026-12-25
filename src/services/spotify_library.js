// Read only rendered library cards or the selected playlist's track rows.
// Spotify virtualizes long lists, so advance by less than a viewport per poll.
(() => {
  if (location.origin !== "https://open.spotify.com") return null;
  const path = location.pathname.replace(/^\/intl-[^/]+/, "");
  const library = /^\/collection(?:\/(?:playlists|tracks))?\/?$/.test(path) || path === "/";
  if (!library && !/^\/playlist\/[a-zA-Z0-9]{22}$/.test(path)) return null;
  const main = document.querySelector("main") || document.querySelector('[data-testid="main-view"]');
  if (!main || document.querySelector('[data-testid="login-button"]') && library) return null;
  const rows = [];
  const text = node => (node?.innerText || node?.textContent || "").trim().split("\n")[0].slice(0,512);
  const links = (el,kind) => Array.from(el.querySelectorAll('a[href*="/'+kind+'/"]'));
  const key = (el,kind) => el?.pathname.match(new RegExp("/"+kind+"/([a-zA-Z0-9]{22})/?$"))?.[1];
  const art = el => el.querySelector("img")?.src.match(/^https:\/\/i\.scdn\.co\/image\/([a-f0-9]{40})$/)?.[1];
  let anchor, total = 0;
  const seen = new Set();
  if (library) {
    // Current Spotify renders playlist URIs inside a virtual library grid,
    // alongside an unrelated navigation bar and links in the main view.
    const grids = Array.from(document.querySelectorAll('[role="grid"]'))
      .filter(el => !main.contains(el));
    // Keep scanning the library even when the visible rows contain only
    // albums or artists. Never fall back to recommendations in the main view.
    const grid = grids.find(el => el.hasAttribute("aria-rowcount"))
      || grids.find(el => el.querySelector('[id*="spotify:"],[aria-labelledby*="spotify:"]'));
    const root = grid || document.querySelector('[data-testid="left-sidebar"],[data-testid="your-library"]')
      || document.querySelector('[id*="spotify:playlist:"]')?.closest('nav,aside,[role="grid"]');
    anchor = grid?.querySelector('[role="row"]') || grid;
    if (!root) return null;
    for (const el of root.querySelectorAll('[id*="spotify:playlist:"],[aria-labelledby*="spotify:playlist:"]')) {
      const match = (el.id+" "+el.getAttribute("aria-labelledby")).match(/spotify:playlist:([a-zA-Z0-9]{22})/);
      const card = el.closest('[role="listitem"],[role="row"],li') || el;
      const title = text(card);
      if (match && title && !seen.has(match[1])) {
        seen.add(match[1]);
        rows.push({id:match[1],title,cover:art(card)});
        anchor ||= card;
      }
    }
    for (const link of links(root,"playlist")) {
      const id = key(link,"playlist");
      const card = link.closest('[data-testid="grid-container"] > *,[data-encore-id="card"],[role="listitem"],[role="row"]') || link.parentElement;
      const title = text(link) || text(card) || link.getAttribute("aria-label");
      if (id && title && !seen.has(id)) {
        seen.add(id);
        rows.push({id,title,cover:art(card)});
        anchor ||= link;
      }
    }
  } else {
    const first = main.querySelector('[data-testid="tracklist-row"]');
    const grid = first?.closest('[role="grid"],[aria-rowcount]');
    if (!grid) return null;
    total = Number(grid.getAttribute("aria-rowcount")) || 0;
    for (const row of grid.querySelectorAll('[data-testid="tracklist-row"]')) {
      const track = links(row,"track")[0];
      const id = key(track,"track");
      const index = Number(row.closest("[aria-rowindex]")?.getAttribute("aria-rowindex"));
      if (!id || !index || !text(track)) continue;
      const duration = Array.from(row.querySelectorAll('[role="gridcell"]'),text).findLast(t=>/^\d+:\d\d(:\d\d)?$/.test(t));
      const seconds = duration?.split(":").reduce((n,v)=>n*60+Number(v),0);
      rows.push({id,index,title:text(track),artist:links(row,"artist").map(text).join("; "),album:text(links(row,"album")[0]),seconds,cover:art(row)});
      anchor = row;
    }
  }
  if (!anchor) return null;
  let scroll=anchor.parentElement;
  while (scroll && !(scroll.clientHeight>0 && scroll.scrollHeight>scroll.clientHeight+1 && /auto|scroll/.test(getComputedStyle(scroll).overflowY))) scroll=scroll.parentElement;
  const end=!scroll || scroll.scrollTop+scroll.clientHeight>=scroll.scrollHeight-2;
  if (library) {
    // The sidebar is virtualized. An initial, partially populated grid can
    // look complete for several polls while Spotify restores the library.
    const now = performance.now();
    const scan = window.__rpCatalogScan ??= { pass: 0 };
    if (scroll && !scan.started) {
      scan.started = true;
      if (scroll.scrollTop > 0) {
        scroll.scrollTop = 0;
        return {path:"/collection/playlists",rows:[],end:false,total};
      }
    }
    const grid = anchor.closest('[role="grid"]');
    const count = Number(grid?.getAttribute("aria-rowcount"));
    if (scroll && count > 0) {
      // The DOM can still describe the previous viewport after a scroll.
      // Wait until the center row actually exists before advancing again.
      const middle = Math.ceil(count * (scroll.scrollTop + scroll.clientHeight / 2) / scroll.scrollHeight);
      if (!grid.querySelector('[aria-rowindex="' + middle + '"]')) {
        return {path:"/collection/playlists",rows,end:false,total};
      }
    }
    const edge = scan.pass ? !scroll || scroll.scrollTop <= 1 : end;
    const signature = JSON.stringify([scroll?.scrollHeight, rows.map(r => r.id)]);
    if (!edge || signature !== scan.signature) {
      scan.signature = signature;
      scan.since = now;
    }
    if (edge && now - scan.since >= 1000) {
      if (scan.pass || !scroll || scroll.scrollHeight <= scroll.clientHeight) {
        return {path:"/collection/playlists",rows,end:true,total};
      }
      scan.pass = 1;
      scan.since = now;
    }
    if (scroll && (!edge || scan.pass && scroll.scrollTop > 1)) {
      // Only count confirmed movement, not repeated polls of pending rows.
      if (scan.top !== scroll.scrollTop) {
        scan.top = scroll.scrollTop;
        scan.step = (scan.step || 0) + 1;
      }
      const step = Math.max(1, Math.floor(scroll.clientHeight * 0.6));
      scroll.scrollTop = Math.max(0, scroll.scrollTop + (scan.pass ? -step : step));
    }
    return {path:"/collection/playlists",rows,end:false,total,scan_step:scan.step};
  }
  if (scroll && total > 1) {
    // A tall viewport can scroll past still-loading rows. Advance only through
    // contiguous rendered tracks, and revisit the first gap if necessary.
    const cursor = window.__rustPlayerScan ??= {path, next:2};
    if (cursor.path !== path) {cursor.path=path; cursor.next=2;}
    const indexes=new Set(rows.filter(r=>r.title).map(r=>r.index));
    const grid=anchor.closest('[aria-rowcount],[role="grid"]');
    cursor.unavailable ??= new Set();
    for (const row of grid.querySelectorAll('[data-testid="tracklist-row"]')) {
      const i=Number(row.closest('[aria-rowindex]')?.getAttribute('aria-rowindex'));
      if (!i) continue;
      if (indexes.has(i)) cursor.unavailable.delete(i);
      else if (text(row) && row.querySelector('[role="gridcell"]')) {
        indexes.add(i);
        cursor.unavailable.add(i);
      }
    }
    const before = cursor.next;
    while (indexes.has(cursor.next)) cursor.next++;
    // A non-track row (for example a removed episode) can have an index
    // but no playable link. Only skip it after repeated stable observations.
    if (cursor.next === before && rows[0].index <= before && rows.at(-1).index > before) {
      cursor.wait = (cursor.wait || 0) + 1;
      if (cursor.wait >= 8) { cursor.unavailable.add(before); cursor.next++; cursor.wait = 0; }
    } else cursor.wait = 0;
    if (cursor.next > total) return {path,rows,end:true,total,unavailable:cursor.unavailable.size};
    if (cursor.next <= total) {
      const rowHeight = anchor.getBoundingClientRect().height;
      const offset = (cursor.next - rows.at(-1).index)*rowHeight;
      const top = anchor.getBoundingClientRect().top - scroll.getBoundingClientRect().top;
      scroll.scrollTop += top + offset - scroll.clientHeight * 0.32;
      return {path,rows,end:false,total};
    }
  } else if (!end) scroll.scrollTop+=Math.max(1,Math.floor(scroll.clientHeight*0.66));
  return {path,rows,end,total};
})()
