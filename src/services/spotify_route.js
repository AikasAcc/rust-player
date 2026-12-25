// Dispatch one route per settled selection. Never click a button on the
// previous document, even if the new URL has already been published.
((route, preview = false) => {
  if (location.origin !== "https://open.spotify.com" || !/^\/track\/[A-Za-z0-9]{22}$/.test(route)) return;
  // Speculation must never change the playing document, its buttons or history.
  const hint = document.getElementById("rp-next-track");
  if (preview) {
    const link = hint || document.createElement("link");
    link.id = "rp-next-track";
    link.rel = "prefetch";
    link.as = "document";
    link.href = route;
    if (!hint) document.head.appendChild(link);
    return;
  }
  hint?.remove();
  const previous = document.querySelector("main h1");
  window.__rpRoute = {route, previous, text:previous?.textContent, since:performance.now()};
  history.pushState(null, "", route);
  window.dispatchEvent(new PopStateEvent("popstate", {state:history.state}));
})
