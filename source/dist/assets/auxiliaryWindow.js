// The first native request can arrive as soon as we signal readiness.
// Wait for Tauri's asynchronous listener registration, including on a cold start.
export function signalReady(...registrations) {
  let mounted = true;
  Promise.all(registrations)
    .then(() => mounted && window.__TAURI_INTERNALS__?.invoke("auxiliary_ready"))
    .catch(error => console.error("Window initialization failed", error));
  return () => { mounted = false; };
}

export function pollWhileVisible(refresh, interval) {
  let timer;
  function sync() {
    clearInterval(timer);
    if (document.hidden) return;
    refresh();
    timer = setInterval(refresh, interval);
  }
  document.addEventListener("visibilitychange", sync);
  sync();
  return () => {
    clearInterval(timer);
    document.removeEventListener("visibilitychange", sync);
  };
}
