// Shared by chat, screen questions and quick text actions.
let sequence = 0;

export function startAiStream(send, handlers, listen, api, tr) {
  const id = Date.now() * 1000 + (++sequence % 1000);
  const subscriptions = [];
  let closed = false;
  let started = false;
  let received = "";

  async function cleanup(action) {
    try { await action(); }
    catch (error) { console.warn("Notch Island AI cleanup failed", error); }
  }

  function close() {
    if (closed) return false;
    closed = true;
    for (const off of subscriptions.splice(0)) void cleanup(off);
    return true;
  }

  // The same failure can arrive as both ai:error and a rejected command.
  function fail(reason) {
    if (!close()) return;
    const message = typeof reason === "string" ? reason : reason?.message;
    handlers.onError(message?.trim() || tr("Ошибка запроса к ИИ.", "AI request failed."));
  }

  function chunk(text) {
    if (closed || !text) return;
    received += text;
    handlers.onChunk(text);
  }

  function complete() {
    if (!received.trim()) {
      fail(tr("Модель не вернула текст. Повторите запрос или проверьте модель в настройках.",
        "The model returned no text. Try again or check the model in Settings."));
    } else if (close()) handlers.onDone();
  }

  async function subscribe(name, callback) {
    const off = await listen(name, callback);
    // Stop or a failed sibling subscription can win the registration race.
    if (closed) void cleanup(off);
    else subscriptions.push(off);
  }

  async function run() {
    await Promise.all([
      subscribe("ai:chunk", event => { if (event.id === id) chunk(event.text); }),
      subscribe("ai:error", event => { if (event.id === id) fail(event.message); }),
      subscribe("ai:done", doneId => { if (doneId === id && !closed) complete(); })
    ]);
    if (closed) return;
    started = true;
    const result = await send(id);
    if (closed) return;
    // Tauri may resolve the command before the last queued WebView events.
    if (result?.text?.startsWith(received)) chunk(result.text.slice(received.length));
    complete();
  }

  void run().catch(fail);
  return () => {
    if (close() && started) void cleanup(() => api.aiCancel(id));
  };
}
