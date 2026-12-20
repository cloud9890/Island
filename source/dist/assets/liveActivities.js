import {activeSessions} from "./deskTools.js";

const none = [];
const transfers = s => s.settings?.moduleShelf === false ? none : s.phoneTransfers || none;
const downloads = s => s.settings?.showDownloads === false ? none : s.downloads;
const active = job => job.phase === "active";
const clock = seconds => {
  const whole = Math.max(0, seconds);
  const pad = n => String(n).padStart(2, "0");
  return (whole >= 3600 ? Math.floor(whole/3600)+":" : "") +
    pad(Math.floor(whole/60)%60) + ":" + pad(whole%60);
};
const remaining = (timer, now) => Math.max(0, timer.endsAt != null ? timer.endsAt - now : timer.left || 0);
const ratio = (size, total) => total > 0 ? Math.max(0, Math.min(1, size / total)) : null;
const paths = {
  live:"M2 12h5l3-8 4 16 3-8h5",
  timer:"M10 2h4m-2 0v3m0 5v4l3 2M4 13a8 8 0 1 0 16 0 8 8 0 1 0-16 0",
  phone:"M7 2h10a1 1 0 0 1 1 1v18a1 1 0 0 1-1 1H7a1 1 0 0 1-1-1V3a1 1 0 0 1 1-1M11 18h2",
  download:"M12 3v12m-5-5 5 5 5-5M4 16v4h16v-4",
  record:"M3 6h12v12H3zM15 10l6-3v10l-6-3",
  agents:"M3 4h18v16H3zM7 9l3 3-3 3m6 0h4",
  mic:"M9 6a3 3 0 0 1 6 0v5a3 3 0 0 1-6 0zM5 11a7 7 0 0 0 14 0M12 18v4"
};

export function makeLiveActivities(React, store, timers, api, tr, size, showAgents) {
  const h = React.createElement;
  function icon(name, width=16) {
    return h("svg",{width,height:width,viewBox:"0 0 24 24",fill:"none",stroke:"currentColor",
      strokeWidth:1.85,strokeLinecap:"round",strokeLinejoin:"round","aria-hidden":true},h("path",{d:paths[name]}));
  }
  // Subscribe to counts here. A transfer's individual chunks must never resize the island.
  function useCombined() {
    const files = store(s => transfers(s).filter(active).length +
      (s.settings?.downloadsInPill === "badge" ? 0 : downloads(s).length));
    const running = timers(s => s.timer.endsAt != null);
    return files > 0 && files + Number(running) > 1;
  }
  function useNow(enabled) {
    const [now,set] = React.useState(Date.now);
    React.useEffect(()=>{
      if (!enabled) return;
      set(Date.now());
      const tick = setInterval(()=>set(Date.now()),1000);
      return ()=>clearInterval(tick);
    },[enabled]);
    return now;
  }
  function Icon() {
    const busy = store(s=>!!s.recording || downloads(s).length > 0 || transfers(s).length > 0);
    const timer = timers(s=>s.timer.endsAt != null || s.timer.left != null);
    return h("span",{className:"la-icon","data-busy":busy || timer},icon("live"));
  }
  function Pill() {
    const jobs = store(transfers).filter(active);
    const files = store(s=>s.settings?.downloadsInPill === "badge" ? none : downloads(s));
    const timer = timers(s=>s.timer);
    const running = timer.endsAt != null;
    const now = useNow(running);
    const group = (kind, items) => {
      if (!items.length) return null;
      const progress = items.every(x=>x.total>0) ? ratio(
        items.reduce((sum,x)=>sum+(x.bytes ?? x.size ?? 0),0),
        items.reduce((sum,x)=>sum+x.total,0)) : null;
      return h("span",null,icon(kind,14),items.length>1?items.length+"× ":"",
        progress===null ? size(items.reduce((n,x)=>n+(x.speed || 0),0))+tr("/с","/s") : Math.floor(progress*100)+"%");
    };
    return h("button",{className:"la-pill",type:"button",title:tr("Текущие задачи","Live Activities"),
      onClick:e=>{e.stopPropagation();store.getState().open("click","live")}},
      group("phone",jobs),group("download",files),
      running && h("span",null,icon("timer",14),clock(Math.ceil(remaining(timer,now)/1000))));
  }
  function Board() {
    const rec = store(s=>s.recording);
    const timer = timers(s=>s.timer);
    const jobs = store(transfers);
    const files = store(downloads);
    const agents = store(s=>s.license.pro && s.settings?.agentsStatus !== false ? s.agents : none);
    const privacy = store(s=>s.settings?.showPrivacy === false ? null : s.privacy);
    const now = useNow((!!rec && !rec.paused) || timer.endsAt != null || agents.length > 0);
    const [busy,setBusy] = React.useState(false);
    const [error,setError] = React.useState("");
    const rows=[];
    const go = tab=>()=>store.getState().setTab(tab);
    const pause = tr("Пауза","Pause"), resume = tr("Продолжить","Resume");
    async function run(fn) {
      if (busy) return;
      setBusy(true);
      setError("");
      try { await fn(); } catch(reason) { setError(String(reason)); }
      finally { setBusy(false); }
    }
    function button(label,click) {
      return h("button",{type:"button",onClick:()=>run(click),disabled:busy},label);
    }
    function row(key,kind,title,detail,progress,...controls) {
      rows.push(h("article",{key,"data-kind":kind},
        h("span",{className:"la-symbol"},icon(kind,18)),
        h("div",{className:"la-body"},h("strong",{title},title),h("small",null,detail),
          progress!=null && h("progress",{max:1,value:progress,"aria-label":title})),
        ...controls));
    }
    if(rec) {
      const elapsed=(rec.elapsedMs || 0)+(rec.paused?0:Math.max(0,now-rec.startedAt));
      row("record","record",tr("Запись экрана","Screen recording"),
        [rec.format?.toUpperCase(),clock(Math.floor(elapsed/1000)),rec.paused&&tr("Приостановлено","Paused")].filter(Boolean).join(" · "),null,
        button(rec.paused?resume:pause,()=>api.recordPause(!rec.paused)),
        button(tr("Стоп","Stop"),()=>api.recordStop()));
    }
    if(timer.endsAt!=null || timer.left!=null) {
      const left=remaining(timer,now);
      const paused=timer.left!=null;
      row("timer","timer",timer.label || tr("Таймер","Focus timer"),
        clock(Math.ceil(left/1000))+(paused?tr(" · Пауза"," · Paused"):""),ratio(timer.total-left,timer.total),
        button(paused?resume:pause,()=>paused?timers.getState().resume():timers.getState().pause()),
        button(tr("Заметки","Notes"),go("note")));
    }
    function fileRow(item,phone) {
      const progress=ratio(item.bytes ?? item.size ?? 0,item.total);
      const title=phone ? (item.incoming?tr("С телефона","From phone"):tr("На телефон","To phone")) : tr("Загрузка","Download");
      const speed=item.phase==="paused"?tr("Пауза","Paused"):item.phase==="waiting"?tr("Ожидание","Waiting"):
        item.speed>0 ? size(item.speed)+tr("/с","/s") : size(item.bytes ?? item.size ?? 0);
      const detail=[title,progress===null?null:Math.floor(100*progress)+"%",speed].filter(Boolean).join(" · ");
      row((phone?"ph":"dl")+item.id,phone?"phone":"download",item.name,detail,progress,
        phone?button(tr("Полка","Shelf"),go("shelf")):
          item.path && button(tr("В папке","Show in folder"),()=>api.openPath(item.path,true)));
    }
    jobs.forEach(item=>fileRow(item,true));
    files.forEach(item=>fileRow(item,false));
    const sessions=activeSessions(agents,now).filter(a=>a.state!=="done");
    if(sessions.length) {
      const waiting=sessions.filter(a=>a.state==="waiting").length;
      row("agents","agents",tr("Агенты","Coding agents"),
        tr("Активно: ","Active: ")+sessions.length+tr(" · Ожидают: "," · Waiting: ")+waiting,null,
        button(tr("Открыть","Open"),showAgents));
    }
    for(const [type,title] of [["mic",tr("Микрофон","Microphone")],["cam",tr("Камера","Camera")]]) {
      const apps=privacy?.[type];
      if(apps?.length) row(type,type==="mic"?"mic":"record",title,apps.join(", "),null);
    }
    return h("section",{className:"la-board","aria-label":tr("Текущие задачи","Live Activities")},
      error && h("div",{role:"alert"},error),
      rows.length ? h(React.Fragment,null,
        h("header",{className:"la-heading"},icon("live",20),h("strong",null,tr("Сейчас","In progress")),h("span",null,rows.length)),
        h("div",{className:"la-rows scroll-thin"},rows)) :
      h("div",{className:"la-empty"},icon("live",30),
        h("strong",null,tr("Сейчас нет активных задач","No live activities")),
        h("p",null,tr("Здесь появятся таймер, запись, передачи и загрузки.","Timers, recordings, transfers and downloads appear here.")),
        button(tr("Настроить таймер","Set a timer"),go("note"))));
  }
  return {Icon,Pill,Board,useCombined};
}
