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
  document:{querySelector:q=>q==="main h1" ? heading :
    q.includes("now-playing-widget-v2") ? widget :
    q.includes("action-bar-row") || q.includes("user-widget-avatar") ? primary : null},
  navigator:{},HTMLMediaElement:class extends EventTarget {play(){return 42;}}
};
context.window=context.top=context;
const route=run("route");
route("/track/"+b+"?redirect=1");
assert.equal(context.location.pathname,"/track/"+a);
route("/track/"+b);
time=300;
assert.equal(run("state").canStart,false);
heading={textContent:"new"};
assert.equal(run("state").canStart,true);
assert.equal(run("state").current_id,a);
ad=true;
assert.equal(run("state").ad,true);
run("clock");
const player = new context.HTMLMediaElement();
Object.assign(player,{duration:125.7,currentTime:1.75});
assert.equal(player.play(),42);
player.dispatchEvent(new Event("playing"));
assert.equal(context.__rpClock().position,1750);
player.dispatchEvent(new Event("ended"));
assert.equal(context.__rpClock().ends,1);
console.log("Spotify route, widget identity, ad and media clock checks passed.");
