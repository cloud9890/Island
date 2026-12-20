// The native window and the dock own all geometry outside this panel.
const symbols = {
  chevron:"m9 5 7 7-7 7",
  route:"M2 15V5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2h-2M6 17H4a2 2 0 0 1-2-2M6 21l6-7 6 7z",
  sound:"M10 4 5 9H2v6h3l5 5zM14 8q4 4 0 8m4-11q7 7 0 14",
  quiet:"M10 4 5 9H2v6h3l5 5zM14 8q4 4 0 8",
  mute:"M10 4 5 9H2v6h3l5 5zM16 9l6 6m0-6-6 6",
  sun:"M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0ZM12 1v2m0 18v2M1 12h2m18 0h2M4 4l1.5 1.5m13 13L20 20M4 20l1.5-1.5m13-13L20 4",
  check:"m4 12 5 5L20 6", close:"m6 6 12 12M6 18 18 6",
  bolt:"M14 2 5 14h6l-1 8 9-12h-6z",
  battery:"M3 7h16v10H3zM22 10v4M6.5 10.5v3m3-3v3m3-3v3",
  display:"M2 4h20v13H2zM8 21h8m-4-4v4",
  music:"M8 18V6l12-3v12M8 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0M20 15a3 3 0 1 1-6 0 3 3 0 0 1 6 0"
};
const clamp = n => Math.max(0,Math.min(100,Math.round(n)));
const confirmMs=4000;

export function makeControlCenter(R,store,api,tr,parts) {
  const {createElement:h,useState,useEffect,useRef}=R;
  const icon=(name,size=18)=>h("svg",{width:size,height:size,viewBox:"0 0 24 24",stroke:"currentColor",
    strokeWidth:2,strokeLinecap:"round",strokeLinejoin:"round",fill:"none","aria-hidden":true},
    h("path",{d:symbols[name]}));
  const action=(label,fn,body,props={})=>h("button",{type:"button",title:label,"aria-label":label,onClick:fn,...props},body);

  function Toggle({id,title,on,busy,flip,detail,hint,more}) {
    const state=on===null?"none":on===undefined?"loading":String(on);
    const label=busy?tr("Переключаю…","Switching…"):on===null?tr("Нет адаптера","No adapter"):
      on===undefined?"…":detail||(on?tr("Вкл.","On"):tr("Выкл.","Off"));
    const Symbol=parts.icons[id+(on===false&&parts.icons[id+"Off"]?"Off":"")];
    return h("div",{className:"cc-toggle-row"},
      h("button",{type:"button","data-control":id,"data-on":state,"aria-pressed":!!on,"aria-busy":busy,
        disabled:on==null||busy,title:hint||title,onClick:flip},
        h("span",{className:"cc-round"},h(Symbol,{size:20})),
        h("span",{className:"cc-label"},h("strong",null,title),h("small",null,label))),
      more&&action(more.label,more.open,icon("chevron",14),{["data-"+id+"-list"]:true,className:"cc-more"}));
  }

  // Serialize writes and coalesce drag samples. A slow monitor must not apply
  // an earlier level after the user releases the slider.
  function Level({kind,name,value,write,failed,disabled,mark,muted,extra}) {
    const [draft,paint]=useState(null);
    const queue=useRef({busy:false,next:null,timer:null,alive:false,last:0});
    useEffect(()=>{
      const q=queue.current;
      q.alive=true;
      return ()=>{q.alive=false};
    },[]);
    async function flush(){
      const q=queue.current;
      // Always commit the last gesture even if the tab closes before the write.
      if(q.busy||q.next===null)return;
      const wait=q.last+(kind==="brightness"?175:32)-performance.now();
      if(wait>0){clearTimeout(q.timer);q.timer=setTimeout(flush,wait);return}
      const send=q.next;
      q.next=null;q.busy=true;q.last=performance.now();
      try{await write(send)}
      catch(err){if(q.alive)failed(String(err))}
      finally{
        q.busy=false;
        if(q.next!==null)flush();
        else if(q.alive)paint(null);
      }
    }
    function change(n){
      if(disabled)return;
      const next=clamp(n);
      paint(next);queue.current.next=next;flush();
    }
    const level=draft??clamp(value);
    return h("div",{className:"cc-fader","data-fader":kind,"data-muted":!!muted,"data-disabled":!!disabled},
      h("div",{className:"cc-fill",style:{height:level+"%"}}),
      h("input",{type:"range",min:0,max:100,step:1,value:level,disabled,
        "aria-label":name,"aria-orientation":"vertical","aria-valuetext":level+"%",title:name,
        ["data-"+kind+"-slider"]:true,onChange:e=>change(e.currentTarget.valueAsNumber),
        onWheel:e=>{if(e.deltaY){e.stopPropagation();change(level+(e.deltaY<0?5:-5))}}}),
      h("span",{className:"cc-readout","aria-hidden":true},disabled?"—":level+"%"),
      h("span",{className:"cc-symbol","aria-hidden":true},icon(mark,23)),extra);
  }

  function Levels({audio,failed}){
    const [screens,setScreens]=useState(null);
    const [selected,pick]=useState(null);
    const revision=useRef(0);
    useEffect(()=>{
      let live=true;
      const poll=async()=>{
        const ticket=revision.current;
        try{
          const list=await api.brightnessList();
          if(live&&ticket===revision.current)setScreens(list);
        }catch{if(live)setScreens(old=>old??[])}
      };
      poll();
      const id=setInterval(poll,10000);
      return ()=>{live=false;clearInterval(id)};
    },[]);
    const screen=screens?.find(s=>s.id===selected)??screens?.[0];
    const sound=audio?.muted?"mute":audio?.level>.5?"sound":audio?.level?"quiet":"mute";
    const brightness=tr("Яркость","Brightness");
    const volume=tr("Громкость","Volume");
    const many=screens?.length>1;
    const nextScreen=many?screens[(screens.indexOf(screen)+1)%screens.length]:null;
    return h(R.Fragment,null,
      h(Level,{key:screen?.id||"display",kind:"brightness",value:screen?.level??0,disabled:!screen,
        name:screen?brightness+(screen.name?" · "+screen.name:""):tr("Яркость недоступна","Brightness unavailable"),
        mark:"sun",failed,
        write:async n=>{
          const ticket=++revision.current;
          const list=await api.brightnessSet(screen.id,n);
          if(ticket===revision.current)setScreens(list);
        },
        extra:many&&action(tr("Следующий экран","Next display")+" · "+nextScreen.name,()=>pick(nextScreen.id),
          h(R.Fragment,null,icon("display",14),screens.indexOf(screen)+1),{className:"cc-screen"})}),
      h(Level,{kind:"volume",name:volume,value:(audio?.level??0)*100,disabled:!audio,muted:audio?.muted,mark:sound,
        failed,write:async n=>{const state=await api.volumeSet(n/100);if(state?.level!=null)store.setState({audio:state})}}));
  }

  function Media({audio,route,failed}) {
    const track=store(s=>s.settings?.moduleMedia===false?null:s.media);
    const art=store(s=>s.cover);
    const output=tr("Выход звука","Audio output");
    const mute=audio?.muted?tr("Включить звук","Unmute"):tr("Выключить звук","Mute");
    const flipMute=()=>api.volumeMuteToggle().catch(e=>failed(String(e)));
    const speaker=audio?.muted?"mute":"sound";
    return h("section",{className:"cc-media","data-playing":!!track?.playing,"aria-label":tr("Медиа","Media")},
      track&&art&&h("img",{className:"cc-ambience",src:art,alt:"",draggable:false}),
      h("div",{className:"cc-media-head"},
        track&&art?h("img",{className:"cc-cover",key:track.key||track.title,src:art,alt:"",draggable:false}):
          h("span",{className:"cc-cover cc-placeholder"},icon(track?"music":speaker,25)),
        h("div",{className:"cc-audio-buttons"},
          audio&&action(mute,flipMute,icon(speaker,15),{"aria-pressed":!!audio.muted}),
          action(output,route,icon("route",17),{"data-output-list":true}))),
      h("div",{className:"cc-label",key:track?.title||"output"},
        h("strong",{title:track?.title},track?.title||tr("Нет воспроизведения","Not Playing")),
        h("small",{title:track?.artist||audio?.device},track?.artist||audio?.device||output)),
      track?h("div",{className:"cc-player"},h(parts.Playback,{playing:track.playing})):
        action(output,route,[h("span",{key:"name"},output),h("span",{key:"arrow"},icon("chevron",12))],{className:"cc-route"}));
  }

  function Outputs({audio,close,failed}) {
    const [devices,fill]=useState(null);
    const [pending,setPending]=useState(false);
    useEffect(()=>{
      let live=true;
      api.audioDevices().then(d=>{if(live)fill(d)}).catch(e=>{if(live){fill([]);failed(String(e))}});
      return ()=>{live=false};
    },[]);
    const title=tr("Выход звука","Audio output");
    return h("div",{className:"cc-sheet","data-output-sheet":true},
      h("header",null,h("strong",null,title),action(tr("Закрыть","Close"),close,icon("close"))),
      audio?.chosen&&h("small",null,tr("Здесь меняется устройство Windows. Для острова выбрано своё устройство.","This changes the Windows output. Island uses a device selected in Settings.")),
      h("div",{className:"scroll-thin cc-items"},devices===null?"…":devices.length?devices.map(device=>
        h("button",{type:"button",key:device.id,disabled:pending,"aria-pressed":device.default,onClick:async()=>{
          if(pending)return;
          setPending(true);
          try{
            const ok=await api.audioSetDefault(device.id);
            if(!ok)throw new Error(tr("Не удалось сменить устройство","Windows could not switch audio outputs"));
            close();
          }
          catch(e){failed(String(e));setPending(false)}
        }},icon("sound",16),device.name,device.default&&icon("check",16))
      ):tr("Нет устройств","No output devices")));
  }

  function Battery({battery}){
    const level=clamp(battery.percent);
    const color=battery.plugged?"#39d783":battery.saver?"#ffd34c":level<=20?"#ff625a":"#56d77b";
    return h("div",{"data-control":"battery"},
      h("span",{className:"cc-battery",style:{"--charge":level+"%","--charge-color":color}},
        icon(battery.plugged?"bolt":"battery",19)),
      h("span",{className:"cc-label"},h("strong",null,level+"%"),
        h("small",null,battery.plugged?tr("От сети","Plugged in"):battery.saver?tr("Экономия","Battery saver"):tr("Батарея","Battery"))));
  }

  function Power({canSleep,failed}){
    const [armed,arm]=useState(null);
    const timeout=useRef(null);
    useEffect(()=>()=>clearTimeout(timeout.current),[]);
    function request(id){
      clearTimeout(timeout.current);
      if(id==="sleep"&&!canSleep){
        arm(null);failed(tr("Спящий режим недоступен","Windows does not support sleep on this PC"));return;
      }
      if(id!=="lock"&&armed!==id){
        arm(id);timeout.current=setTimeout(()=>arm(null),confirmMs);return;
      }
      arm(null);
      store.getState().close();
      api.powerAction(id).catch(e=>store.getState().pushPeek({kind:"error",message:String(e)}));
    }
    return h("div",{className:"cc-power"},[
      ["lock",tr("Блокировка","Lock")],["sleep",tr("Сон","Sleep")],
      ["restart",tr("Перезапуск","Restart")],["shutdown",tr("Выключить","Shut Down")]
    ].map(([id,label])=>{
      const ready=armed===id,off=id==="sleep"&&!canSleep;
      const again=tr("Ещё раз","Press again");
      return h("button",{key:id,type:"button","data-power":id,"data-armed":ready,"data-off":off,
        "aria-label":ready?label+" · "+again:label,title:off?tr("Спящий режим недоступен","Sleep unavailable"):label,
        onClick:()=>request(id)},
        h("span",{className:"cc-round"},h(parts.icons[id],{size:20})),
        h("small",null,ready?again:label),
        ready&&h("i",{style:{animationDuration:confirmMs+"ms"}}));
    }));
  }

  return function ControlCenter(){
    const [status,update]=useState(null);
    const [sheet,open]=useState(null);
    const [pending,busy]=useState("");
    const [error,report]=useState("");
    const requests=useRef(0);
    const ask=store(s=>s.vpnAsk);
    const battery=store(s=>s.battery);
    const audio=store(s=>s.audio);
    const network=parts.network(store(s=>s.settings?.controlsNet),status);
    const vpnEnabled=store(s=>s.settings?.showVpn!==false);
    const vpns=status?.vpns||[];
    const active=vpns.find(v=>v.on);
    const ready=vpns.filter(v=>v.ready);
    const only=vpns.length===1?vpns[0]:ready.length===1?ready[0]:null;
    useEffect(()=>{if(Date.now()-ask<3000)open("vpn")},[ask]);
    useEffect(()=>{
      if(!error)return;
      const id=setTimeout(()=>report(""),4200);
      return ()=>clearTimeout(id);
    },[error]);
    useEffect(()=>{
      if(pending)return;
      let live=true;
      const poll=()=>{
        const ticket=++requests.current;
        api.controlsGet().then(data=>{if(live&&ticket===requests.current)update(data)})
          .catch(()=>{if(live)report(tr("Нет данных Windows","Windows controls are unavailable"))});
      };
      poll();
      const id=setInterval(poll,3000);
      return ()=>{live=false;clearInterval(id)};
    },[pending]);
    const close=()=>open(null);
    async function change(id,on,previous){
      if(pending)return;
      requests.current++;
      busy(id.startsWith("vpn:")?"vpn":id);report("");
      try{
        if(id==="ethernet")await api.takeFocus();
        if(previous)await api.controlsSet("vpn:"+previous,false);
        update(await api.controlsSet(id,on));
      }catch(e){report(String(e))}
      finally{
        busy("");
        if(id==="ethernet")api.releaseFocus();
      }
    }
    const pickVpn=v=>{
      close();
      change("vpn:"+v.id,!v.on,!v.on&&active?active.id:null);
    };
    function radio(id,title,label,hint){
      const on=status?.[id];
      return h(Toggle,{id,title,hint,on,busy:pending===id,flip:()=>change(id,!on),
        more:label&&on!=null?{label,open:()=>open(id)}:null});
    }
    const vpnSheet=()=>h("div",{className:"cc-sheet","data-vpn-choice":true},
      h("header",null,h("strong",null,tr("Выберите VPN","Choose a VPN")),action(tr("Закрыть","Close"),close,icon("close"))),
      h("div",{className:"scroll-thin cc-items"},vpns.length?vpns.map(v=>
        h("button",{key:v.id,type:"button","data-vpn-pick":v.id,"data-on":v.on,"aria-pressed":v.on,
          onClick:()=>pickVpn(v)},h(parts.icons.vpn,{size:17}),v.name,v.on&&icon("check",16))):
          tr("Нет доступных VPN","No VPN connections available")));
    return h("div",{className:"cc-center"},
      h("div",{className:"cc-main","data-controls-strip":true,inert:!!sheet},
        h("section",{className:"cc-radios","aria-label":tr("Подключения","Connections")},
          network==="ethernet"?radio("ethernet","Ethernet",null,tr("Windows запросит права администратора","Windows will request administrator permission")):
            radio("wifi","Wi-Fi",tr("Сети Wi-Fi","Wi-Fi networks")),
          radio("bluetooth","Bluetooth",tr("Устройства Bluetooth","Bluetooth devices")),
          vpnEnabled&&vpns.length>0&&h(Toggle,{id:"vpn",title:"VPN",on:!!active,detail:active?.name,busy:pending==="vpn",
            flip:()=>active?pickVpn(active):only?pickVpn(only):open("vpn"),
            more:vpns.length>1?{label:tr("Выбор VPN","VPN connections"),open:()=>open("vpn")}:null})),
        h(Media,{audio,route:()=>open("output"),failed:report}),
        h(Levels,{audio,failed:report}),
        h("div",{className:"cc-side"},
          radio("dark",tr("Тёмная тема","Dark Mode")),
          battery&&h(Battery,{battery}))),
      h("div",{className:"cc-footer",inert:!!sheet},h(parts.Load),h(Power,{canSleep:!status||status.canSleep,failed:report})),
      sheet==="wifi"&&h(parts.Wifi,{radioOn:status?.wifi===true,onClose:close}),
      sheet==="bluetooth"&&h(parts.Bluetooth,{radioOn:status?.bluetooth===true,onClose:close}),
      sheet==="vpn"&&vpnSheet(),
      sheet==="output"&&h(Outputs,{audio,close,failed:report}),
      error&&h("button",{type:"button","data-control-note":true,role:"alert",onClick:()=>report(""),title:error},error));
  };
}
