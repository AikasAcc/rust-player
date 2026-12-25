// No browser, credentials or network calls required.
const { strict: assert } = require("node:assert");
const fs = require("node:fs");
const vm = require("node:vm");
const path = require("node:path");
const run = name => vm.runInNewContext(fs.readFileSync(
  path.join(__dirname, "../src/services/spotify_" + name + ".js"), "utf8"), context);
const a = "A".repeat(22), b = "B".repeat(22);
let time = 0, heading = {textContent:"old"}, ad = false;
const primary = {getAttribute:()=>"",getClientRects:()=>[1]};
const widget = {getAttribute:()=> "spotify:track:" + a,querySelector:q=>ad && q.includes("ad-controls") ? {} : null};
const context = {
  location:{origin:"https://open.spotify.com", pathname:"/track/"+a},
  history:{pushState:(_a,_b,route)=>context.location.pathname=route},
  PopStateEvent:class {},dispatchEvent:()=>{},performance:{now:()=>time},
  document:{querySelectorAll:()=>[],querySelector:q=>q==="main h1" ? heading :
    q.includes("now-playing-widget-v2") ? widget :
    q.includes("action-bar-row") || q.includes("user-widget-avatar") ? primary : null},
  navigator:{},HTMLMediaElement:class extends EventTarget {play(){return 42;}}
};
context.document.getElementById=()=>null;
context.window=context.top=context;
const route=run("route");
route("/track/"+b+"?redirect=1");
assert.equal(context.location.pathname,"/track/"+a);
route("/track/"+b);
time=300;
assert.equal(run("state")().canStart,false);
heading={textContent:"new"};
assert.equal(run("state")().canStart,true);
assert.equal(run("state")().current_id,a);
// Preparing a page does not change the playing widget or press any button.
let hint;
context.document.getElementById=()=>hint;
context.document.createElement=()=>({remove(){hint=undefined;}});
context.document.head={appendChild:link=>{hint=link;}};
route("/track/"+"C".repeat(22), true);
assert.equal(hint.rel,"prefetch");
assert.equal(hint.href,"/track/"+"C".repeat(22));
assert.equal(context.location.pathname,"/track/"+b);
assert.equal(context.__rpRoute,undefined);
assert.equal(run("state")().canStart,true);
assert.equal(run("state")().current_id,a);
ad=true;
assert.equal(run("state")().ad,true);
assert.equal(run("state")().canStart,false);
ad=false;
const originalQuery=context.document.querySelector;
let breakActive=true;
const bar={querySelector:q=>breakActive && q.includes("ad-countdown-timer") ? {} : null};
context.document.querySelector=q=>q.includes("now-playing-bar") ? bar :
  q.includes("ad-slot") ? {} : originalQuery(q);
assert.equal(run("state")().ad,true);
assert.equal(run("state")().canStart,false);
let skips=0;
const skip={getAttribute:k=>k==="aria-label"?"Werbung überspringen":null,
  getClientRects:()=>[1],click:()=>skips++,disabled:true};
bar.querySelectorAll=()=>[primary,skip];
run("state")(true);
assert.equal(skips,0);
skip.disabled=false;
run("state")(false);
assert.equal(skips,0);
run("state")(true);
run("state")(true);
assert.equal(skips,1);
breakActive=false;
run("state")(true);
assert.equal(skips,1);
assert.equal(run("state")().ad,false);
assert.equal(run("state")().canStart,true);
widget.getAttribute=()=>"spotify:ad:test";
assert.equal(run("state")().ad,true);
widget.getAttribute=()=>"spotify:track:"+b;
widget.querySelector=q=>q.includes("context-item-link") ? {innerText:"Werbung"} : null;
assert.equal(run("state")().ad,false);
run("clock");
const player = new context.HTMLMediaElement();
Object.assign(player,{duration:125.7,currentTime:1.75});
assert.equal(player.play(),42);
player.dispatchEvent(new Event("playing"));
assert.equal(context.__rpClock().position,1750);
const canvas = new context.HTMLMediaElement();
Object.assign(canvas,{duration:7.299,currentTime:0.1,tagName:"VIDEO",loop:true});
canvas.play();
canvas.dispatchEvent(new Event("playing"));
assert.equal(context.__rpClock().position,1750);
canvas.loop=false;
canvas.dispatchEvent(new Event("playing"));
assert.equal(context.__rpClock(126000).duration,125700);
canvas.dispatchEvent(new Event("ended"));
assert.equal(context.__rpClock(126000).ends,0);
player.dispatchEvent(new Event("ended"));
assert.equal(context.__rpClock().ends,1);
// A short song or stale countdown must never qualify as a spot.
const spot = new context.HTMLMediaElement();
Object.assign(spot,{duration:30,currentTime:1,playbackRate:1,seekable:{length:1,end:()=>30}});
spot.play();
spot.dispatchEvent(new Event("playing"));
context.__rpClock(30000);
widget.getAttribute=()=>"spotify:ad:test";
breakActive=true;
skip.disabled=true;
for (const position of [1,1.1,2.2,15,29.4]) {
  spot.currentTime=position;
  assert.equal(run("state")(true).ad,true);
  assert.equal(spot.currentTime,position);
  assert.equal(spot.playbackRate,1);
}
assert.equal(skips,1);
context.document.querySelectorAll=()=>[{textContent:"You're skipping too fast"}];
const cooldown=run("state")().retry_ms;
assert.ok(cooldown>59000 && cooldown<=60000);
const deadline=context.__rpRetryUntil;
run("state")();
assert.equal(context.__rpRetryUntil,deadline);
console.log("Spotify route, widget identity, ad and media clock checks passed.");
