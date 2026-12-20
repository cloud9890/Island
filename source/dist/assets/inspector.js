import {useGlide} from "./flow.js";

export function makeInspector(R,tr){
  const h=R.createElement;
  const icon=(path,size=16)=>h("svg",{width:size,height:size,viewBox:"0 0 24 24",fill:"none",stroke:"currentColor",strokeWidth:1.65,strokeLinecap:"round",strokeLinejoin:"round","aria-hidden":true},h("path",{d:path}));
  const icons={
    idle:"M6 8h12a4 4 0 0 1 0 8H6a4 4 0 0 1 0-8Z",
    music:"M9 17V6l11-3v11M9 17a3 3 0 1 1-6 0 3 3 0 0 1 6 0M20 14a3 3 0 1 1-6 0 3 3 0 0 1 6 0",
    home:"M3 9V4h5M16 4h5v5M21 15v5h-5M8 20H3v-5M8 10h8v4H8z"
  };
  const scenes=[
    ["idle",tr.bind(null,"Свёрнут","Folded")],
    ["music",tr.bind(null,"Музыка","Music")],
    ["home",tr.bind(null,"Открыт","Expanded")]
  ];
  function General({children}){
    const [index,choose]=R.useState(0);
    const tabs=R.useRef(null);
    const groups=[];
    for(const child of children){
      if(child?.props?.className==="ni-section")groups.push({heading:child,rows:[]});
      else groups[groups.length-1].rows.push(child);
    }
    useGlide(R,index,tabs,"[aria-pressed=true]");
    const names=[tr("Система","System"),tr("Видимость","Visibility"),tr("Вид","Appearance"),tr("Музыка","Music"),tr("Часы","Timing")];
    return h("div",{className:"ni-groups"},
      h("div",{className:"ni-group-tabs",ref:tabs,role:"group","aria-label":tr("Общее","General")},groups.map(({heading},i)=>
        h("button",{key:i,type:"button","aria-pressed":index===i,"aria-controls":"ni-group-"+i,onClick:()=>choose(i)},
          h("span",{className:"island-highlight","aria-hidden":true}),heading.props.children[0],names[i]))),
      groups.map(({heading,rows},i)=>h("div",{className:"ni-group ni-form",id:"ni-group-"+i,key:i,hidden:i!==index},
        heading,rows)));
  }

  function Preview({Stage,options}){
    const [mode,set]=R.useState("idle");
    const current=options.live?options.scene:mode;
    const tabs=R.useRef(null);
    useGlide(R,current,tabs,"[aria-pressed=true]");
    const canPlay=options.s.moduleMedia!==false;
    const active=!canPlay&&(current==="music"||current==="home")?"idle":current;
    return h("aside",{"data-stage-slot":true},
      h("div",{className:"ni-studio"},
        h("div",{className:"ni-screen"},
          h(R.Suspense,{fallback:h("div",{style:{height:180}})},h(Stage,{...options,scene:active}))),
        h("div",{className:"ni-mode",role:"group",ref:tabs,"aria-label":tr("Предпросмотр","Preview")},
          scenes.map(([id,label])=>h("button",{type:"button",key:id,"aria-pressed":active===id,
            disabled:!canPlay&&id!=="idle",onClick:()=>set(id)},
            h("span",{className:"island-highlight","aria-hidden":true}),icon(icons[id],15),label())))));
  }

  function Heading({title,id}){
    const labels={general:tr("Остров","Island"),character:tr("Остров","Island"),holidays:tr("Остров","Island"),updates:tr("Приложение","Application")};
    return h("header",{className:"ni-page-title"},h("span",null,labels[id]||tr("Инструменты","Tools")),h("h2",null,title));
  }
  return {General,Preview,Heading};
}
