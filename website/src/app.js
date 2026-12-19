import gsap from 'gsap';
import ScrollTrigger from 'gsap/ScrollTrigger';
import './site.css';
import './mobile.css';

const root=document.documentElement;
const $=s=>document.querySelector(s);
const all=s=>Array.from(document.querySelectorAll(s));
if($('.opening'))start();

function start(){
  gsap.registerPlugin(ScrollTrigger);
  const media=matchMedia('(prefers-reduced-motion: reduce)');
  const clips=all('main video');
  const visible=new Set(),stopped=new Set();
  const dialog=$('dialog'),menu=$('.menu'),nav=$('nav'),motion=$('.motion');
  let paused=media.matches,motionContext,expanded;
  const steps=$('.steps'),links=all('.steps a');
  const scenes=links.map(link=>$(link.hash));
  let active=-1;
  function trackChapter(){
    const middle=innerHeight/2;
    const index=scenes.findIndex(el=>{
      const r=el.getBoundingClientRect();
      return r.top<=middle&&r.bottom>middle;
    });
    if(index===active)return;
    active=index;
    steps.classList.toggle('active',active>=0);
    steps.classList.toggle('on-dark',[0,2,4].includes(index));
    links.forEach((link,i)=>link.setAttribute('aria-current',i===index?'step':'false'));
  }
  document.addEventListener('scroll',trackChapter,{passive:true});
  window.addEventListener('resize',trackChapter);
  trackChapter();
  const closeMenu=()=>{
    nav.classList.remove('show');
    menu.setAttribute('aria-expanded','false');
  };
  menu.addEventListener('click',()=>{
    menu.setAttribute('aria-expanded',String(nav.classList.toggle('show')));
  });
  document.addEventListener('click',e=>{if(!menu.contains(e.target))closeMenu()});
  document.addEventListener('keydown',e=>{
    if(e.key==='Escape'&&nav.classList.contains('show')){closeMenu();menu.focus()}
  });
  function load(v){if(!v.hasAttribute('src'))v.src=v.dataset.file}
  function label(v){
    const fig=v.closest('figure');
    if(!fig)return;
    fig.classList.toggle('paused',v.paused);
    fig.querySelector('.toggle').setAttribute('aria-label',(v.paused?'Play ':'Pause ')+fig.querySelector('figcaption span').firstChild.textContent.trim()+' video');
  }
  function update(v){
    if(document.hidden||dialog.open||!visible.has(v)||stopped.has(v)){v.pause();return}
    load(v);
    v.play().catch(()=>label(v));
  }
  const sync=()=>clips.forEach(update);
  const observer=new IntersectionObserver(entries=>{
    for(const {target,isIntersecting,intersectionRatio} of entries){
      if(isIntersecting&&intersectionRatio>=.24)visible.add(target);else visible.delete(target);
      update(target);
    }
  },{threshold:[0,.24]});
  for(const v of clips){
    v.addEventListener('play',()=>label(v));
    v.addEventListener('pause',()=>label(v));
    label(v);
    observer.observe(v);
    const fig=v.closest('figure');
    if(!fig)continue;
    fig.querySelector('.toggle').addEventListener('click',()=>{
      if(v.paused){stopped.delete(v);load(v);v.play().catch(()=>label(v))}
      else{stopped.add(v);v.pause()}
    });
    fig.querySelector('.expand').addEventListener('click',()=>{
      expanded=v.cloneNode();
      expanded.controls=true;
      expanded.muted=true;
      expanded.loop=false;
      load(expanded);
      dialog.querySelector('div').replaceChildren(expanded);
      dialog.querySelector('p').textContent=v.getAttribute('aria-label');
      dialog.showModal();
      sync();
      if(!paused)expanded.play().catch(()=>{});
    });
  }
  dialog.querySelector('.dismiss').onclick=()=>dialog.close();
  dialog.addEventListener('click',e=>{if(e.target===dialog)dialog.close()});
  dialog.addEventListener('close',()=>{
    expanded.pause();expanded.remove();expanded=null;sync();
  });
  document.addEventListener('visibilitychange',sync);
  function setMotion(off){
    paused=off;
    const anchor=document.elementFromPoint(innerWidth/2,innerHeight/2)?.closest('section');
    const offset=anchor?.getBoundingClientRect().top;
    motionContext?.revert();
    root.classList.toggle('still',off);
    root.classList.toggle('animated',!off);
    motion.querySelector('span').textContent=off?'Play motion':'Pause motion';
    if(anchor&&scrollY>0){
      const top=anchor.offsetTop-Math.max(offset,-Math.max(0,anchor.offsetHeight-innerHeight));
      window.scrollTo({top,behavior:'instant'});
    }
    if(off)clips.forEach(v=>stopped.add(v));else stopped.clear();
    sync();
    if(!off)motionContext=gsap.context(animate);
  }
  motion.addEventListener('click',()=>setMotion(!paused));
  media.addEventListener('change',()=>setMotion(media.matches));
  setMotion(paused);
}

function animate(){
  const intro=gsap.timeline({defaults:{ease:'power3.out',duration:1}});
  intro.from('.hero h1 span',{y:30,autoAlpha:0,stagger:.08})
    .from('.hero-copy p',{y:18,opacity:0},.15)
    .from('.capsule',{scale:.78,opacity:0,ease:'back.out(1.8)'},.28);
  const scrub=(trigger,start,end)=>gsap.timeline({defaults:{ease:'none'},scrollTrigger:{trigger,start,end,scrub:.55,invalidateOnRefresh:true}});
  scrub('.opening','top top','bottom 15%')
    .to('.hero .sky',{scale:1.48,yPercent:-8},0)
    .to('.hero-copy',{yPercent:-47,opacity:0,duration:.42},0)
    .to('.corners, .hero header',{opacity:0,duration:.15},0);
  all('.chapter').forEach((section,index)=>{
    const at=s=>section.querySelector(s);
    const direction=index===2?-1:1;
    scrub(section,'top 96%','top 7%')
      .from(at('.label'),{x:-30*direction,opacity:0,duration:.42},0)
      .from(at('h2'),{y:60,opacity:0,duration:.5},.06)
      .from(at('.description'),{y:30,opacity:0,duration:.46},.18)
      .from(at('.picture'),{scale:index===0?.62:.86,rotation:index===4?0:3*direction,xPercent:index===0||index===4?0:11*direction,yPercent:16,opacity:0,duration:.8},.1)
      .from(at('figcaption'),{opacity:0,y:12,duration:.3},.52);
    scrub(section,'top bottom','bottom top')
      .fromTo(at('.aura'),{scale:.67,xPercent:-50,yPercent:-41,x:0,y:0},{scale:1.28,xPercent:-50,yPercent:-60,x:0,y:0})
      .to(at('figure'),{yPercent:-3,scale:1.035},0);
  });
  gsap.from('.faq details',{y:24,opacity:0,stagger:.08,duration:.7,ease:'power2.out',scrollTrigger:{trigger:'.faq',start:'top 78%'}});
  scrub('.download','top bottom','center center')
    .from('.download .sky',{scale:1.28},0)
    .from('.cta img',{scale:.6,rotation:-12,y:70,opacity:0},0)
    .from('.cta h2,.cta p,.cta .button',{y:55,opacity:0,stagger:.06},.04);
}
