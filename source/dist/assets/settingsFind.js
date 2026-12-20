// Search rendered, translated labels. Never index values from input fields.
export function makeSettingsFind(React,tr) {
  const h=React.createElement;
  return function SettingsFind({pages,go}) {
    const [text,change]=React.useState("");
    const [index,select]=React.useState(0);
    const input=React.useRef(null),root=React.useRef(null);
    const query=text.trim().toLocaleLowerCase();
    const results=React.useMemo(()=>{
      if(!query)return [];
      const terms=query.split(/\s+/);
      const matches=s=>terms.every(term=>s.toLocaleLowerCase().includes(term));
      const list=[];
      for(const page of pages) {
        if(matches(page.label)) list.push({page,label:page.label});
        const section=document.getElementById(page.id);
        if(!section)continue;
        for(const row of section.querySelectorAll("[data-setting-row],.ni-section")) {
          const label=(row.matches(".ni-section")?row:row.querySelector("[data-setting-title]"))?.textContent?.trim();
          if(!label)continue;
          const hint=row.querySelector("[data-settings-hint]")?.textContent || "";
          if(matches(label+" "+hint))list.push({page,label,row,secondary:!matches(label)});
        }
      }
      return list.sort((a,b)=>Number(!!a.secondary)-Number(!!b.secondary));
    },[query,pages]);
    const reset=()=>{change("");select(0)};
    React.useEffect(()=>{
      const focus=e=>{
        if((e.ctrlKey||e.metaKey) && e.key.toLowerCase()==="k" && !e.target.closest?.('input,textarea,[contenteditable=true]')){
          e.preventDefault();input.current?.focus();
        }
      };
      document.addEventListener("keydown",focus);
      return ()=>document.removeEventListener("keydown",focus);
    },[]);
    React.useEffect(()=>{
      root.current?.querySelector('[aria-selected=true]')?.scrollIntoView({block:"nearest"});
    },[index,query]);
    function choose(result){
      if(!result)return;
      reset();
      input.current?.blur();
      go(result.page.id);
      const group=result.row?.closest(".ni-group");
      if(group?.hidden)document.querySelector('[aria-controls="'+group.id+'"]')?.click();
      requestAnimationFrame(()=>requestAnimationFrame(()=>{
        const row=result.row?.matches(".ni-section")?group:result.row;
        if(!row?.isConnected || !row.getClientRects().length)return;
        const pane=row.closest("[data-settings-scroll]");
        const section=row.closest("[data-settings-page]");
        if(!pane||!section)return;
        const preview=section.querySelector("[data-stage-slot]");
        const offset=preview && getComputedStyle(preview).position==="sticky" && getComputedStyle(section).display!=="grid"?preview.offsetHeight:0;
        pane.scrollTop+=row.getBoundingClientRect().top-pane.getBoundingClientRect().top-offset-16;
        row.querySelector("button:not(:disabled),input:not(:disabled),select:not(:disabled)")?.focus({preventScroll:true});
        row.classList.add("find-hit");
        setTimeout(()=>row.classList.remove("find-hit"),2000);
      }));
    }
    function keys(e) {
      if(e.key==="Escape"){
        e.stopPropagation();reset();input.current.blur();return;
      }
      if(!query)return;
      if(e.key==="Enter"){e.preventDefault();choose(results[index]);return}
      if(!["ArrowUp","ArrowDown"].includes(e.key)||!results.length)return;
      e.preventDefault();
      select((index+(e.key==="ArrowDown"?1:-1)+results.length)%results.length);
    }
    const placeholder=tr("Найти настройку","Find a setting");
    return h("div",{className:"ni-find",ref:root,onBlur:e=>{if(!e.currentTarget.contains(e.relatedTarget))reset()}},
      h("label",null,
        h("svg",{viewBox:"0 0 24 24",width:16,height:16,stroke:"currentColor",fill:"none",strokeWidth:2,"aria-hidden":true},
          h("circle",{cx:10,cy:10,r:7}),h("path",{d:"m15.5 15.5 5 5",strokeLinecap:"round"})),
        h("input",{ref:input,role:"combobox",value:text,autoComplete:"off","aria-label":placeholder,placeholder,
          "aria-controls":"ni-results","aria-expanded":!!query,"aria-autocomplete":"list",
          "aria-activedescendant":results[index]?"ni-match-"+index:undefined,
          onChange:e=>{change(e.target.value);select(0)},onKeyDown:keys}),
        !text&&h("kbd",null,"Ctrl K")),
      h("div",{id:"ni-results",role:"listbox",hidden:!query,"aria-label":placeholder,className:"scroll-thin"},
        results.length?results.map((result,i)=>h("button",{
          role:"option","aria-selected":i===index,id:"ni-match-"+i,type:"button",tabIndex:-1,key:i,
          onMouseDown:e=>e.preventDefault(),onClick:()=>choose(result)},
          h("span",null,result.label),result.row&&h("small",null,result.page.label))):
          h("p",null,tr("Ничего не найдено","No matching settings"))));
  };
}
