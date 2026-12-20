(v => {
  if (location.origin !== "https://open.spotify.com") return false;
  const slider = document.querySelector('[data-testid="volume-bar"] input[type="range"]');
  if (!slider || slider.disabled) return false;
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
  if (Math.abs(slider.valueAsNumber-v)<0.0001) return true;
  slider.step='0.001';
  set.call(slider,String(v));
  for (const type of ['input','change']) slider.dispatchEvent(new Event(type,{bubbles:true}));
  slider.dispatchEvent(new KeyboardEvent('keyup',{key:'ArrowRight',bubbles:true}));
  return true;
})
