// Per-QR state stays in the Notch Island webview. Never keep paths, URLs or text.
export function makePhoneDock(React, store, bridge, translate, formatSize) {
  const h = React.createElement;
  const t = translate;
  const empty = [];
  const rows = s => s.phoneTransfers || empty;
  const recent = s => s.phoneHistory || empty;
  const isLive = job => job.phase === "active";
  const visible = s => s.settings?.moduleShelf !== false && rows(s).some(isLive);
  const pct = item => Math.min(99, Math.floor(100 * item.bytes / Math.max(1, item.total)));
  const label = item => item.incoming ? t("С телефона","From phone") : t("На телефон","To phone");
  let cleanup;

  function schedule() {
    clearTimeout(cleanup);
    const jobs = rows(store.getState());
    if (!jobs.length) return;
    const next = Math.min(...jobs.map(j => j.at + (isLive(j) ? 12000 : 1800000)));
    cleanup = setTimeout(() => {
      const now = Date.now();
      const current = rows(store.getState()).filter(j => now - j.at < 1800000)
        .map(j => isLive(j) && now - j.at >= 12000 ? {...j,phase:"waiting"} : j);
      store.setState({phoneTransfers:current});
      schedule();
    }, Math.max(50, next - Date.now()));
  }

  function state(phone) {
    const previous = store.getState().phone;
    const pending = phone.access?.devices?.some(d=>!d.approved && !previous?.access?.devices?.some(old=>old.id===d.id));
    if (!phone.running || !previous?.running || previous.token !== phone.token) {
      clearTimeout(cleanup);
      store.setState({phone,phoneTransfers:[],phoneHistory:[],phoneRecent:[],phoneDevicesOpen:phone.running});
    } else store.setState(pending ? {phone,phoneDevicesOpen:true} : {phone});
  }

  function transfer(event) {
    const current = store.getState();
    if (!current.phone?.running) return;
    const item = {...event, at:Date.now()};
    const list = rows(current).filter(j => j.id !== item.id);
    if (isLive(item) || item.phase === "paused") list.push(item);
    const patch = {phoneTransfers:list.sort((a,b)=>a.id.localeCompare(b.id))};
    if (["done","failed","cancelled"].includes(item.phase)) {
      patch.phoneHistory = [item, ...recent(current)].slice(0,50);
    }
    store.setState(patch);
    schedule();
  }

  function Pill() {
    const live = store(rows).filter(isLive);
    if (!live.length) return null;
    const sum = key => live.reduce((n,item)=>n+item[key],0);
    const percent = pct({bytes:sum("bytes"),total:sum("total")});
    const direction = live.every(j=>j.incoming) ? "↓" : live.every(j=>!j.incoming) ? "↑" : "↕";
    return h("button", {className:"phone-live",title:t("Открыть передачи","Open transfers"),
      onClick:event=>{event.stopPropagation();store.getState().open("click","shelf");}},
      h("b",null,direction),
      h("span",{className:"phone-live-name"},live.length === 1 ? live[0].name : live.length + t(" в передаче"," transferring")),
      h("span",{className:"phone-live-rate"},formatSize(sum("speed"))+t("/с","/s")),
      h("strong",null,percent+"%"),
      h("i",{style:{width:percent+"%"}}));
  }

  function row(item, history) {
    const phase = item.phase;
    const status = phase === "paused" ? t("Пауза","Paused") :
      phase === "waiting" ? t("Ожидание","Waiting") :
      phase === "failed" ? t("Прервано","Interrupted") :
      phase === "cancelled" ? t("Отменено","Cancelled") :
      phase === "done" ? formatSize(item.total) : pct(item)+"%";
    const time = new Date(item.at).toLocaleTimeString([], {hour:"2-digit",minute:"2-digit"});
    return h("div",{key:item.id,className:"phone-job",title:label(item)+" · "+item.name},
      h("div",null,h("b",null,item.incoming?"↓":"↑"),h("span",null,item.name)),
      h("small",null,history ? time : isLive(item) ? formatSize(item.speed)+t("/с","/s") : label(item),h("strong",null,status)),
      !history && h("progress",{max:item.total||1,value:item.bytes,"aria-label":item.name}));
  }

  function List({offered}) {
    const queue = store(rows);
    const history = store(recent);
    const [past, setPast] = React.useState(false);
    const tab = (flag,name) => h("button",{type:"button","aria-pressed":past===flag,onClick:()=>setPast(flag)},name);
    const offers = offered.map(file =>
      h("div",{key:file.id,"data-phone-offered":file.name,className:"phone-offer"},
        h("span",{title:file.name},file.name),
        h("small",null,file.taken ? "✓" : formatSize(file.size)),
        h("button",{title:t("Убрать с телефона","Take it back"),onClick:()=>void bridge.phoneUnsend(file.id)},"×")));
    return h("div",{className:"phone-list"},
      h("div",{className:"phone-switch"},tab(false,t("Очередь","Queue")),tab(true,t("История","History"))),
      h("div",{className:"phone-scroll scroll-thin"},
        past ? history.length ? [
          h("button",{key:"clear",className:"phone-clear",onClick:()=>store.setState({phoneHistory:[]})},
            t("Очистить историю","Clear history")),
          ...history.map(item=>row(item,true))
        ] : h("p",null,t("Здесь будут передачи этого сеанса.","Transfers from this session will appear here.")) :
        [ ...queue.map(item=>row(item,false)),
          offers.length ? h("div",{key:"offers",className:"phone-offers"},
            h("small",null,t("На телефоне","On phone")),offers) :
            !queue.length && h("p",{key:"hint"},t("Перетащите файл в зону «На телефон».","Drop a file on the Notch Island’s “To the phone” zone.")) ]));
  }
  function AccessButton() {
    const open = store(s=>s.phoneDevicesOpen);
    const requests = store(s=>s.phone?.access?.devices?.filter(d=>!d.approved).length || 0);
    return h("button",{className:"phone-access-button press","aria-pressed":!!open,
      onClick:()=>store.setState({phoneDevicesOpen:!open})},
      open ? t("К файлам","Back to files") : t("Устройства","Devices")+(requests ? " ("+requests+")" : ""));
  }

  function Devices({qr}) {
    const phone=store(s=>s.phone);
    const {devices=[],fingerprint=""}=phone.access || {};
    const [image,setImage]=React.useState(null);
    const [busy,setBusy]=React.useState(false);
    const [error,setError]=React.useState("");
    const [renew,setRenew]=React.useState(false);
    React.useEffect(()=>{
      let alive=true;
      setImage(null);
      if(phone.url) qr.toDataURL(phone.url,{width:320,margin:3,errorCorrectionLevel:"M"})
        .then(src=>{if(alive)setImage(src);}).catch(()=>{if(alive)setError(t("Ошибка QR-кода","QR unavailable"));});
      return ()=>{alive=false;};
    },[phone.url,qr]);

    async function decide(id,action) {
      if(busy)return;
      setBusy(true);
      setError("");
      try {
        if(action==="renew") await bridge.phoneRenew();
        else await bridge.phoneAccess(id,action);
      } catch (e) {setError(String(e));}
      finally { setBusy(false);setRenew(false); }
    }
    const requests=devices.filter(d=>!d.approved);
    const approved=devices.filter(d=>d.approved);
    function request(d) {
      return h("div",{className:"phone-request",key:d.id},
        h("div",{className:"phone-person"},h("strong",null,d.name),h("b",null,d.code)),
        h("div",{className:"phone-permit"},
          h("button",{disabled:busy,onClick:()=>decide(d.id,"once")},t("На сеанс","Allow once")),
          h("button",{disabled:busy,onClick:()=>decide(d.id,"trust")},t("На 30 дней","Trust 30 days")),
          h("button",{disabled:busy,onClick:()=>decide(d.id,"revoke")},t("Нет","Deny"))));
    }
    function person(d){
      const status=d.online?t("В сети","Online"):t("Не в сети","Offline");
      const until=d.expires ? t("до ","until ")+new Date(d.expires).toLocaleDateString() : t("этот сеанс","this session");
      return h("div",{className:"phone-person",key:d.id},
        h("div",null,h("strong",null,d.name),h("span",null," "+(d.id.slice(0,6))),
          h("small",null,status+" · "+until)),
        h("button",{disabled:busy,onClick:()=>decide(d.id,"revoke")},t("Забыть","Revoke")));
    }
    return h("section",{className:"phone-devices"},
      h("div",{className:"phone-pair"},
        image ? h("img",{"data-phone-qr":true,src:image,alt:t("Код подключения","Pairing code"),draggable:false}) : h("span",null,"…"),
        h("span",{"data-phone-url":true,title:phone.url},phone.url?.split("/?")[0]),
        h("button",{disabled:busy,onClick:()=>setRenew(!renew)},renew?t("Отмена","Cancel"):t("Новый код","New code"))),
      h("div",{className:"phone-people scroll-thin"},
        h("div",{className:"phone-heading"},h("strong",null,t("Устройства","Devices")),
          h("button",{onClick:()=>store.setState({phoneDevicesOpen:false})},t("К файлам","Files"))),
        error && h("p",{role:"alert"},error),
        renew && h("div",{className:"phone-request"},
          h("p",null,t("Текущие передачи и раздачи остановятся. Доверенные устройства сохранятся.",
            "This stops transfers and clears shared files. Trusted devices stay saved.")),
          h("button",{disabled:busy,onClick:()=>decide(null,"renew")},t("Сменить код","Replace code"))),
        requests.length>0 && h("p",null,t("Подтвердите совпадение кода. Доступ к общим файлам и отправке в буфер обмена.",
          "Match the code first. Approval grants access to shared files and lets this device write to your clipboard.")),
        requests.map(request),
        approved.map(person),
        !requests.length && h("p",null,t("Отсканируйте код в той же сети Wi-Fi. Все подключённые устройства видят общие файлы и могут отправлять текст в буфер обмена.",
          "Scan on the same Wi-Fi. Approved devices can download all offered files and send text to your clipboard.")),
        h("p",null,t("Локальный HTTPS. Перед подключением сверьте SHA-256 сертификата в браузере.",
          "Local HTTPS. Compare the browser’s certificate SHA-256 before connecting.")),
        h("code",null,fingerprint.match(/.{1,4}/g)?.join(" "))));
  }

  return {Pill,List,visible,state,transfer,Devices,AccessButton};
}
