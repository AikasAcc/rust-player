// Dispatch one route per settled selection. Never click a button on the
// previous document, even if the new URL has already been published.
(route => {
  if (location.origin !== "https://open.spotify.com" || !/^\/track\/[A-Za-z0-9]{22}$/.test(route)) return;
  const previous = document.querySelector("main h1");
  window.__rpRoute = {route, previous, text:previous?.textContent, since:performance.now()};
  history.pushState(null, "", route);
  window.dispatchEvent(new PopStateEvent("popstate", {state:history.state}));
})
