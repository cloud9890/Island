// Notch Island desktop tools. UI dependencies come from the existing WebView bundles.
const tracking = /^(?:utm_.+|fbclid|gclid|dclid|msclkid|mc_cid|mc_eid|igshid|gbraid|wbraid|twclid|ttclid|yclid|srsltid|_hsenc|_hsmi)$/i;
const signature = /^(?:sig|signature|x-(?:amz|goog)-signature|oauth_signature|hmac|x-signature|x-ms-signature|x-amz-credential|x-goog-credential|key-pair-id)$/i;

function cleanLink(text) {
  // Preserve the spelling and order of retained parameters, including signed values.
  const hash = text.indexOf("#");
  const base = hash < 0 ? text : text.slice(0, hash);
  const query = base.indexOf("?");
  if (query < 0) return null;
  const kept = [];
  let removed = false;
  for (const pair of base.slice(query + 1).split("&")) {
    let name;
    try { name = decodeURIComponent(pair.split("=", 1)[0]); }
    catch { kept.push(pair); continue; }
    // Removing even a tracking field can invalidate a signed query string.
    if (signature.test(name)) return null;
    if (tracking.test(name)) removed = true;
    else kept.push(pair);
  }
  if (!removed) return null;
  return base.slice(0, query) + (kept.some(Boolean) ? "?" + kept.join("&") : "") + text.slice(base.length);
}

function emailDomain(text) {
  const parts = text.split("@");
  if (parts.length !== 2) return null;
  const [local, domain] = parts;
  if (text.length > 254 || !local || local.length > 64 || domain.length > 253 || local.startsWith(".") ||
      local.endsWith(".") || local.includes("..") || /[\s<>()[\]\\,;:"]/u.test(local)) return null;
  const labels = domain.split(".");
  const label = /^[\p{L}\p{N}](?:[\p{L}\p{M}\p{N}-]*[\p{L}\p{M}\p{N}])?$/u;
  if (labels.length < 2 || /^\d+$/.test(labels.at(-1)) ||
      labels.some(part => part.length > 63 || !label.test(part))) return null;
  return domain;
}

function phoneNumber(text) {
  if (text.length > 40) return null;
  const value = text.replace(/[\u00a0\u2007\u2009\u202f]/g, " ").replace(/[\u2010\u2011]/g, "-");
  if (!/^\+?[\d(][\d(). -]*\d$/.test(value)) return null;
  const digits = value.replace(/\D/g, "");
  if (digits.length < 7 || digits.length > 15) return null;
  if ((value.startsWith("+") && digits.startsWith("0")) || /[.-]{2}|[.-] | [.-]/.test(value)) return null;
  // Avoid turning dates, decimals, version numbers and IPs into dial strings.
  if (/^\d{4}[-. ]\d{1,2}[-. ]\d{1,2}$|^\d{1,2}[-. ]\d{1,2}[-. ]\d{2,4}$/.test(value)) return null;
  if (value.includes(".") && !/^(?:\+?\d{1,3}\.)?\d{3}\.\d{3}\.\d{4}$/.test(value)) return null;
  if (/[()]/.test(value) && !/^(?:\+?\d{1,3} ?)?\(\d{2,5}\) ?[\d -]+$/.test(value)) return null;
  if (!value.startsWith("+")) {
    // Grouped amounts, identification numbers and payment cards.
    if (/^\d{1,3}(?: \d{3}){2,}$/.test(value) ||
        /^\d{4}(?:[ -]\d{4}){2}(?:[ -]\d{1,4})?$/.test(value) ||
        /^\d{4}[ -]\d{6}[ -]\d{5}$/.test(value) ||
        /^\d{3}-\d{2}-\d{4}$/.test(value)) return null;
    if (digits.length > 12 && !value.startsWith("00")) return null;
  }
  if (/^(\d)\1+$/.test(digits) || value.split(/[ .-]+/).length > 6) return null;
  return (value.startsWith("+") ? "+" : "") + digits;
}

function parseRgb(text) {
  const match = /^rgba?\(([^()]*)\)$/i.exec(text);
  if (!match) return null;
  const body = match[1].trim();
  const legacy = body.includes(",");
  const sides = body.split("/");
  if (sides.length > 2 || (legacy && sides.length !== 1)) return null;
  const parts = legacy ? body.split(",").map(v => v.trim()) : sides[0].trim().split(/\s+/);
  const alpha = legacy && parts.length === 4 ? parts.pop() : sides[1]?.trim();
  if (parts.length !== 3) return null;
  if (legacy && parts.some(v => v.endsWith("%") !== parts[0].endsWith("%"))) return null;
  const values = [];
  if (alpha !== undefined) parts.push(alpha);
  for (const [index, part] of parts.entries()) {
    const number = /^(\d+(?:\.\d+)?|\.\d+)(%)?$/.exec(part);
    if (!number) return null;
    const max = number[2] ? 100 : index === 3 ? 1 : 255;
    if (Number(number[1]) > max) return null;
    values.push(Math.round(Number(number[1]) * 255 / max));
  }
  return values;
}

function jsonVersions(text) {
  // Validate first, then reflow tokens without rounding integers or losing duplicate keys.
  JSON.parse(text);
  const tokens = text.match(/"(?:\\.|[^"\\])*"|[{}\[\],:]|[^\s"{}\[\],:]+/g);
  let depth = 0, pretty = "";
  const line = () => "\n" + "  ".repeat(depth);
  for (const [i, token] of tokens.entries()) {
    if (token === "{" || token === "[") {
      pretty += token;
      if (tokens[i + 1] === "}" || tokens[i + 1] === "]") continue;
      if (++depth > 48) return [];
      pretty += line();
    } else if (token === "}" || token === "]") {
      if (tokens[i - 1] !== "{" && tokens[i - 1] !== "[") {
        --depth;
        pretty += line();
      }
      pretty += token;
    } else if (token === ",") pretty += "," + line();
    else pretty += token === ":" ? ": " : token;
    if (pretty.length > 524288) return [];
  }
  return [pretty, tokens.join("")];
}

export function clipboardActions(raw, tr) {
  if (typeof raw !== "string" || raw.length > 65536) return [];
  const text = raw.trim(), actions = [];
  const offer = (label, value, swatch) => {
    if (value && value !== raw && !actions.some(a => a.value === value)) actions.push({ label, value, swatch });
  };
  if (/^https?:\/\/[^\s]+$/i.test(text)) {
    try {
      const url = new URL(text);
      if (!url.username && !url.password) offer(tr("Чистая ссылка", "Clean link"), cleanLink(text));
      offer(tr("Домен", "Domain"), url.hostname);
    } catch { return []; }
  } else if (/^#(?:[a-f\d]{3,4}|[a-f\d]{6}|[a-f\d]{8})$/i.test(text)) {
    const hex = text.length <= 5 ? text.slice(1).replace(/./g, "$&$&") : text.slice(1);
    const rgb = hex.match(/../g).map(n => parseInt(n, 16));
    if (rgb.length === 4) {
      const alpha = Number((rgb.pop() / 255).toFixed(4));
      offer("RGBA", "rgba(" + [...rgb, alpha].join(", ") + ")", text);
    } else offer("RGB", "rgb(" + rgb.join(", ") + ")", text);
  } else if (/^rgba?\(/i.test(text)) {
    const channels = parseRgb(text);
    if (channels) {
      const hex = "#" + channels.map(n => n.toString(16).padStart(2, "0")).join("").toUpperCase();
      offer("HEX", hex, hex);
    }
  } else if (/^[{[]/.test(text)) {
    try {
      const [pretty, compact] = jsonVersions(text);
      offer(tr("Формат JSON", "Format JSON"), pretty);
      offer(tr("Сжать JSON", "Minify JSON"), compact);
    } catch { return []; }
  } else {
    const domain = emailDomain(text);
    if (domain) {
      offer(tr("Домен", "Domain"), domain);
      return actions;
    }
    const phone = phoneNumber(text);
    if (phone) {
      offer(tr("Номер без пробелов", "Clean number"), phone);
      return actions;
    }
    offer(tr("Без лишних пробелов", "Trim spaces"), text.replace(/[ \t]+/g, " "));
    if (/[\r\n]/.test(text)) offer(tr("В одну строку", "Single line"), text.replace(/\s+/g, " "));
  }
  return actions;
}

export function makeClipboard(React, api, tr) {
  const h = React.createElement;
  return function ClipboardActions({clip}) {
    const [feedback, setFeedback] = React.useState("");
    const timer = React.useRef();
    React.useEffect(() => () => clearTimeout(timer.current), []);
    const actions = React.useMemo(() => clip.kind === "text" ? clipboardActions(clip.text, tr) : [], [clip]);
    if (!actions.length) return null;
    async function copy(value) {
      try {
        await api.clipSetText(value);
        setFeedback(tr("Скопировано", "Copied"));
      } catch {
        setFeedback(tr("Не удалось скопировать", "Copy failed"));
      }
      clearTimeout(timer.current);
      timer.current = setTimeout(() => setFeedback(""), 1800);
    }
    return h("div", {className:"desk-clip"},
      h("span", null, tr("Копировать", "Copy")),
      ...actions.map(({label, value, swatch}) => h("button", {
        key:label, type:"button", title:value.slice(0, 250),
        onClick:() => copy(value), "aria-label":tr("Копировать", "Copy") + " · " + label
      }, swatch && h("i", {style:{backgroundColor:swatch}}), label)),
      h("span", {role:"status"}, feedback)
    );
  };
}

const names = {claude:"Claude Code", codex:"Codex", opencode:"OpenCode"};

export function activeSessions(sessions, now) {
  // Mirror the retention windows in agents.rs between hook notifications.
  return sessions.filter(s => now - s.updatedAt < (s.state === "done" ? 30000 : 1200000));
}

// Use the same limits before opening the selector and after attachments load.
export function attachmentLimit(pending, kind, tr) {
  if (kind === "image" && pending.filter(file => file.kind === "image").length >= 3) {
    return tr("Удалите одно из трёх изображений.", "Remove one of the three images first.");
  }
  if (pending.length >= 6) {
    return tr("Удалите одно из шести вложений.", "Remove one of the six attachments first.");
  }
  return "";
}

export function makeDeskTools(React, api, store, chat, tr, afterClose, setService) {
  const h = React.createElement;
  const error = reason => store.getState().pushPeek({kind:"error", message:String(reason)});
  function showChat(dashboard) {
    setService("island");
    store.setState({agentBoard:dashboard});
    store.getState().open("hotkey", "chat");
  }
  function canCapture() {
    const state = chat.getState();
    const notice = state.attaching > 0
      ? tr("Дождитесь загрузки вложений.", "Wait for your attachments to finish loading.")
      : attachmentLimit(state.pending, "image", tr);
    if (!notice) return true;
    showChat(false);
    state.say(notice);
    return false;
  }
  function ask() {
    if (!canCapture()) return;
    store.getState().close();
    afterClose(() => api.captureStart("ask").catch(reason => {
      showChat(false);
      chat.getState().say(String(reason));
    }));
  }
  function receive(data) {
    if (!canCapture()) return;
    showChat(false);
    const state = chat.getState();
    state.say(tr("Проверь выделение и задай вопрос. Нужна модель с поддержкой изображений.",
      "Review the selection and ask a question. Use a model that supports images."));
    state.attachData(tr("Область.jpg", "Screen selection.jpg"), data);
  }
  function icon(path) {
    return h("svg", {width:15, height:15, viewBox:"0 0 24 24", fill:"none", stroke:"currentColor",
      strokeWidth:1.8, strokeLinecap:"round", strokeLinejoin:"round", "aria-hidden":true}, h("path", {d:path}));
  }
  function useSessions() {
    const all = store(s => s.agents);
    const [now, tick] = React.useState(Date.now);
    React.useEffect(() => {
      if (!all.length) return;
      const timer = setInterval(() => tick(Date.now()), 5000);
      return () => clearInterval(timer);
    }, [all.length]);
    return [activeSessions(all, now), now];
  }
  function Toolbar() {
    const [sessions] = useSessions();
    const waiting = sessions.filter(s => s.state === "waiting").length;
    return h("div", {className:"desk-toolbar"},
      h("button", {type:"button", onClick:ask, title:tr("Выделить область экрана", "Select a region to attach to chat")},
        icon("M8 3H4a1 1 0 0 0-1 1v4m13-5h4a1 1 0 0 1 1 1v4M3 16v4a1 1 0 0 0 1 1h4m8 0h4a1 1 0 0 0 1-1v-4M8 9h8v6H8z"),
        tr("Вопрос об экране", "Ask about my screen")),
      h("button", {type:"button", onClick:() => store.setState({agentBoard:true})},
        icon("M3 6h18v13H3zM7 10l3 2.5L7 15m6 0h4"),
        tr("Агенты", "Agents"), sessions.length > 0 && h("b", {"data-waiting":waiting > 0}, sessions.length)));
  }

  function Dashboard() {
    const [sessions, now] = useSessions();
    const [filter, select] = React.useState("all");
    const [connections, setConnections] = React.useState(null);
    const [refresh, reload] = React.useState(0);
    const enabled = store(s => s.settings?.agentsStatus !== false);
    React.useEffect(() => {
      let live = true;
      const original = store.getState().agents;
      api.agentsNow().then(list => {
        if (live && store.getState().agents === original) store.setState({agents:list});
      }).catch(() => {});
      api.agentsConnections().then(info => { if (live) setConnections(info); })
        .catch(() => { if (live) setConnections({}); });
      const focus = () => reload(n => n + 1);
      window.addEventListener("focus", focus);
      return () => { live = false; window.removeEventListener("focus", focus); };
    }, [refresh]);
    const labels = {all:tr("Все","All"), waiting:tr("Ожидают","Waiting"), working:tr("В работе","Working"), done:tr("Готово","Done")};
    const states = {on:tr("Подключён","Connected"), old:tr("Переподключить","Reconnect"),
      missing:tr("Не установлен","Missing"), off:tr("Отключён","Off")};
    const visible = filter === "all" ? sessions : sessions.filter(s => s.state === filter);
    return h("section", {className:"desk-board", "aria-label":tr("Панель агентов","Agent dashboard")},
      h("header", null,
        h("button", {type:"button", onClick:() => store.setState({agentBoard:false})},
          icon("M15 5l-7 7 7 7"), tr("Чат","Chat")),
        h("strong", null, tr("ИИ-агенты","AI agents")),
        h("button", {type:"button", onClick:() => {store.getState().close(); api.openSettings("events").catch(error);}},
          tr("Настроить","Settings"))),
      h("div", {className:"desk-filters"}, ...Object.entries(labels).map(([key,label]) =>
        h("button", {key, type:"button", "aria-pressed":filter === key, onClick:() => select(key)},
          label, h("b", null, key === "all" ? sessions.length : sessions.filter(s => s.state === key).length)))),
      h("div", {className:"desk-list scroll-thin"},
        visible.length ? visible.map(s => {
          const seconds = Math.max(0, Math.floor((now - s.updatedAt) / 1000));
          const age = seconds < 60 ? seconds + tr(" с","s") : Math.floor(seconds / 60) + tr(" мин","m");
          return h("article", {key:s.id},
            h("div", null, h("strong", null, s.project || names[s.agent] || s.agent),
              h("span", {"data-state":s.state}, labels[s.state]), h("time", {title:new Date(s.updatedAt).toLocaleString()}, age)),
            h("p", null, [s.project && (names[s.agent] || s.agent),s.message].filter(Boolean).join(" · ")));
        }) : h("p", {className:"desk-empty"}, sessions.length
          ? tr("Нет сеансов с этим статусом.", "No sessions with this status.")
          : enabled ? tr("Запусти задачу в подключённом терминале.", "Start a task in a connected terminal to see it here.")
          : tr("Включи ИИ-агентов в настройках живых событий.", "Enable AI agents in Live events settings."))),
      h("footer", null, ...Object.entries(names).map(([id,name]) =>
        h("div", {key:id}, name, h("span", {"data-state":connections?.[id]},
          connections ? states[connections[id]] || tr("Нет данных","Unknown") : "…")))));
  }
  const imagePrompts = () => [
    tr("Что здесь показано?", "Explain what I’m seeing"),
    tr("Как исправить эту ошибку?", "How do I fix this error?"),
    tr("Извлеки текст", "Extract the text")
  ];
  return {Toolbar, Dashboard, imagePrompts, ask, receive, showAgents:() => showChat(true)};
}
