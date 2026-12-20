(() => {
  if(location.origin!=="https://open.spotify.com") return null;
  const path=location.pathname.replace(/^\/intl-[^/]+/,"");
  const main=document.querySelector("main") || document.querySelector('[data-testid="main-view"]');
  if(!main || !/^\/(search|artist|album)\//.test(path)) return null;
  const links=(el,kind)=>Array.from(el.querySelectorAll('a[href*="/'+kind+'/"]'));
  const id=(el,kind)=>el?.pathname.match(new RegExp("/"+kind+"/([A-Za-z0-9]{22})/?$"))?.[1];
  const text=el=>(el?.innerText || el?.textContent || "").trim().split("\n")[0].slice(0,512);
  const art=el=>el?.querySelector("img")?.src.match(/^https:\/\/i\.scdn\.co\/image\/([a-f0-9]{40})$/)?.[1];
  const albums=path.endsWith("/albums");
  const artists=path.endsWith("/artists");
  let anchor;
  const rows=[];
  if(albums || artists){
    const kind=albums?"album":"artist";
    for(const a of links(main,kind)){
      const card=a.closest('[data-encore-id="card"]');
      const key=id(a,kind);
      if(!card || !key || !text(a))continue;
      const sub=card.innerText.trim().split("\n").filter(Boolean).at(-1);
      rows.push({id:key,primary:id(links(card,"artist")[0],"artist"),title:text(a),artist:sub.replace(/^\d{4}\s*•\s*/,""),cover:art(card)});
      anchor=card;
    }
  }else{
    const first=main.querySelector('[data-testid="tracklist-row"]');
    const grid=first?.closest('[role=grid],[aria-rowcount]') || main;
    for(const row of grid.querySelectorAll('[data-testid="tracklist-row"]')){
      anchor=row;
      const track=links(row,"track")[0];
      const key=id(track,"track");
      if(!key || !text(track))continue;
      const credits=links(row,"artist");
      const primary=id(credits[0],"artist");
      if(path.startsWith("/artist/") && primary!==path.split("/")[2])continue;
      const time=row.innerText.split("\n").findLast(t=>/^\d+:\d\d(:\d\d)?$/.test(t.trim()));
      const seconds=time?.split(":").reduce((n,v)=>n*60+Number(v),0);
      rows.push({id:key,title:text(track),artist:credits.map(text).join("; "),primary,
        album:text(links(row,"album")[0]),seconds,cover:art(row)});
      anchor=row;
    }
  }
  if(!anchor)return null;
  let scroll=anchor.parentElement;
  while(scroll && !(scroll.clientHeight>0 && scroll.scrollHeight>scroll.clientHeight+1 && /auto|scroll/.test(getComputedStyle(scroll).overflowY)))scroll=scroll.parentElement;
  const end=!scroll || scroll.scrollTop+scroll.clientHeight>=scroll.scrollHeight-2;
  if(!end)scroll.scrollTop+=Math.max(1,Math.floor(scroll.clientHeight*0.68));
  return {rows,end,path};
})()
