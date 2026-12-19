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
  let running = false;
  let mounted = true;
  async function sync() {
    clearTimeout(timer);
    if (!mounted || document.hidden || running) return;
    running = true;
    try {
      await refresh();
    } catch (error) {
      console.error("Could not refresh visible window", error);
    } finally {
      running = false;
      if (mounted && !document.hidden) timer = setTimeout(sync, interval);
    }
  }
  document.addEventListener("visibilitychange", sync);
  sync();
  return () => {
    mounted = false;
    clearTimeout(timer);
    document.removeEventListener("visibilitychange", sync);
  };
}
