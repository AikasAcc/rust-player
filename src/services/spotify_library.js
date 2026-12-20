// Read only rendered library cards or the selected playlist's track rows.
// Spotify virtualizes long lists, so advance by less than a viewport per poll.
(() => {
  if (location.origin !== "https://open.spotify.com") return null;
  const path = location.pathname.replace(/^\/intl-[^/]+/, "");
  const library = path === "/collection/playlists" || path === "/collection" || path === "/";
  if (!library && !/^\/playlist\/[a-zA-Z0-9]{22}$/.test(path)) return null;
  const main = document.querySelector("main") || document.querySelector('[data-testid="main-view"]');
  if (!main || document.querySelector('[data-testid="login-button"]') && library) return null;
  const rows = [];
  const text = node => (node?.innerText || node?.textContent || "").trim().split("\n")[0].slice(0,512);
  const links = (el,kind) => Array.from(el.querySelectorAll('a[href*="/'+kind+'/"]'));
  const key = (el,kind) => el?.pathname.match(new RegExp("/"+kind+"/([a-zA-Z0-9]{22})/?$"))?.[1];
  const art = el => el.querySelector("img")?.src.match(/^https:\/\/i\.scdn\.co\/image\/([a-f0-9]{40})$/)?.[1];
  let anchor, total = 0;
  if (library) {
    const root=path==="/collection/playlists" && links(main,"playlist").length ? main :
      document.querySelector('[data-testid="left-sidebar"],[data-testid="your-library"]') || document.querySelector("nav");
    if (!root) return null;
    for (const el of root.querySelectorAll('[id*="spotify:playlist:"],[aria-labelledby*="spotify:playlist:"]')) {
      const match = (el.getAttribute("aria-labelledby") || el.id).match(/spotify:playlist:([a-zA-Z0-9]{22})/);
      const card = el.closest('[role="listitem"],[role="row"],li') || el;
      const title = text(card);
      if (match && title) {
        rows.push({id:match[1],title,cover:art(card)});
        anchor = card;
      }
    }
    for (const link of links(root,"playlist")) {
      const id = key(link,"playlist");
      const card = link.closest('[data-testid="grid-container"] > *,[data-encore-id="card"],[role="listitem"],[role="row"]') || link.parentElement;
      const title = text(link) || text(card) || link.getAttribute("aria-label");
      if (id && title) {
        rows.push({id,title,cover:art(card)});
        anchor = link;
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
      if (!id || !index) continue;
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
  if (!end) scroll.scrollTop+=Math.max(1,Math.floor(scroll.clientHeight*0.68));
  return {path:library ? "/collection/playlists" : path,rows,end,total};
})()
