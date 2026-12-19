// Run only in the YouTube embed, never in the host or ad frames.
(() => {
  if (location.origin !== "https://www.youtube.com" ||
      !location.pathname.startsWith("/embed/") || window.parent !== window.top) return;

  // Keep the native player, its keyboard controls and fullscreen support.
  // Leave ads, captions, branding and error dialogs alone.
  const install = () => {
    const style = document.createElement("style");
    style.textContent = `
      /* The compact embed renders its controls outside #movie_player. */
      html:not([data-rp-controls]):not(:has(.ad-showing, .ad-interrupting))
        :is(.ytPlayerControlsContainerHost, .new-controls),
      html:not([data-rp-controls]) #movie_player:not(.ad-showing):not(.ad-interrupting)
        :is(.ytp-chrome-top, .ytp-chrome-bottom, .ytp-gradient-top,
            .ytp-gradient-bottom, .ytp-chrome-controls, .ytp-big-mode-controls,
            .ytp-bezel, .ytp-bezel-text-wrapper, .ytp-chrome-center) {
        opacity: 0 !important;
        animation: none !important;
        transition: none !important;
      }`;
    document.head.appendChild(style);
    const root = document.documentElement;
    const show = event => {
      if (event.clientX < 0 || event.clientY < 0 ||
          event.clientX >= innerWidth || event.clientY >= innerHeight) hide();
      else root.setAttribute("data-rp-controls", "");
    };
    const hide = () => root.removeAttribute("data-rp-controls");
    root.addEventListener("pointerenter", show);
    root.addEventListener("pointermove", show, {passive:true});
    root.addEventListener("pointerleave", hide);
    root.addEventListener("pointercancel", hide);
    window.addEventListener("blur", hide);
    window.addEventListener("pointerout", event => {
      if (!event.relatedTarget) hide();
    }, true);
    window.addEventListener("message", event => {
      if (event.source === window.parent && event.origin === "https://rust-player.localhost"
          && event.data === "rp-pointer-left") hide();
    });
  };
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", install, {once:true});
  } else install();
})();
