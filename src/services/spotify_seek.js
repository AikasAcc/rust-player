(ratio => {
  if (location.origin !== "https://open.spotify.com") return;
  const slider = document.querySelector('[data-testid="playback-progressbar"] input[type="range"]');
  if (!slider || slider.disabled || !(Number(slider.max)>0)) return;
  const value = Number(slider.min) + ratio*(Number(slider.max)-Number(slider.min));
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,"value").set.call(slider,String(value));
  for (const type of ["input","change"]) slider.dispatchEvent(new Event(type,{bubbles:true}));
  slider.dispatchEvent(new KeyboardEvent("keyup",{key:"ArrowRight",bubbles:true}));
})
