// Measure the selection only on a change. Never animate the native window's hit region.
const reduceMotion = matchMedia("(prefers-reduced-motion: reduce)");
const move = "cubic-bezier(.18,.89,.22,1)";
const spring = "cubic-bezier(.2,1.24,.32,1)";

export function useGlide(React, value, host, selected, axis="x") {
  const last=React.useRef(null);
  React.useLayoutEffect(()=>{
    const root=host.current;
    const item=root?.querySelector(selected);
    if(!item || !item.offsetWidth) { last.current=null; return; }
    const parent=root.getBoundingClientRect(), rect=item.getBoundingClientRect();
    const next={x:rect.x-parent.x,y:rect.y-parent.y,w:rect.width,h:rect.height,value};
    const prev=last.current;
    last.current=next;
    const light=item.querySelector(".island-highlight");
    if(!prev || value===prev.value || reduceMotion.matches) return;
    const dx=prev.x-next.x,dy=prev.y-next.y;
    if(light && Math.abs(dy)<parent.height && Math.abs(dx)<parent.width){
      light.animate([
        {transform:"translate("+dx+"px,"+dy+"px) scale("+prev.w/next.w+","+prev.h/next.h+")",transformOrigin:"0 0",opacity:.68},
        {transform:"none",transformOrigin:"0 0",opacity:1}
      ],{duration:340,easing:move});
    }
    const hostPanel=root.closest("[data-workspace]")?.querySelector("[data-tab-panel]") ||
      (root.matches("[data-settings-nav]")?document.querySelector("[data-settings-page]:not([hidden])"):null) ||
      root.parentElement?.querySelector(".ni-group:not([hidden])");
    if(!hostPanel) return;
    const sign=(axis==="x"?dx:dy)>0?-1:1;
    const offset=axis==="x"?sign*24+"px 0":"0 "+sign*14+"px";
    const entry=hostPanel.animate([{opacity:.25,translate:offset},{opacity:1,translate:"0 0"}],{duration:340,easing:move});
    const targets=hostPanel.querySelectorAll("[data-home-tile],.la-rows article,.cc-radios,.cc-media,.cc-fader,.cc-side>*,.cc-footer>*,.ni-group:not([hidden])>[data-setting-row],:scope>[data-setting-row],:scope>.ni-form>[data-setting-row]");
    const cascade=Array.from(targets).slice(0,9).map((el,i)=>el.animate(
      [{opacity:.15,translate:"0 8px"},{opacity:1,translate:"0 0"}],
      {duration:300,delay:i*24,easing:move,fill:"backwards"}));
    return ()=>{entry.cancel();cascade.forEach(a=>a.cancel())};
  },[value]);
}

export function useTapMotion(React, ref) {
  React.useEffect(()=>{
    const el=ref.current;
    if(!el)return;
    const tap=e=>{
      if(reduceMotion.matches||e.button!==0)return;
      const target=e.target.closest("[data-home-tile]>.shrink-0,[data-island-tab],button[role=switch],[data-nav],[data-chat-service],[data-media-toggle],[data-phone-open],[data-timer] button");
      if(!target || target.disabled)return;
      const piece=target.querySelector("svg") || target;
      piece.animate([{scale:".84"},{scale:"1"}],{duration:340,easing:spring});
    };
    el.addEventListener("pointerdown",tap);
    return ()=>el.removeEventListener("pointerdown",tap);
  },[]);
}
