const assert = require("node:assert/strict");
const vm = require("node:vm");
const script = new vm.Script(require("node:fs").readFileSync(
  require("node:path").join(__dirname, "../src/services/spotify_library.js"), "utf8"));
let now = 0;
const scroll = {clientHeight:100, scrollHeight:100, scrollTop:0};
const card = {id:"spotify:playlist:"+"A".repeat(22), innerText:"Test", parentElement:scroll,
  closest:()=>card, getAttribute:()=>"", querySelector:()=>null};
const grid = {hasAttribute:()=>true, querySelector:()=>card, querySelectorAll:q=>q.startsWith("a[")?[]:[card]};
const context = vm.createContext({window:{}, performance:{now:()=>now},
  location:{origin:"https://open.spotify.com", pathname:"/collection/playlists"},
  document:{querySelector:q=>q==="main"?{contains:()=>false}:null, querySelectorAll:()=>[grid]},
  getComputedStyle:()=>({overflowY:"auto"})});
function poll(time) { now=time; return script.runInContext(context).end; }
for (const t of [0,150,300,450,900]) assert.equal(poll(t),false);
scroll.scrollHeight=400;
assert.equal(poll(1000),false);
scroll.scrollTop=300;
assert.equal(poll(1200),false);
assert.equal(poll(2800),false);
assert.equal(scroll.scrollTop,240);
for(const t of [2900,3000,3100,3200]) poll(t);
assert.equal(scroll.scrollTop,0);
poll(3400);
card.id="spotify:playlist:"+"B".repeat(22);
assert.equal(poll(4500),false);
assert.equal(poll(6100),true);
console.log("Spotify catalog delayed rows and second pass OK");

// A virtualized grid may temporarily display albums only and lag behind scrolling.
const virtual = {getAttribute:()=>"100", querySelector:()=>null};
card.closest=()=>virtual;
grid.querySelectorAll=()=>[];
context.window={};
scroll.scrollTop=0;
assert.equal(poll(7000),false);
assert.equal(scroll.scrollTop,0);
virtual.querySelector=()=>card;
const result=script.runInContext(context);
assert.equal(result.rows.length,0);
assert.equal(result.scan_step,1);
assert.ok(scroll.scrollTop>0);
