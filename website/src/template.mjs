import {questions,repo,version,installer,bundled} from './content.mjs';
const paths={
 windows:'<path fill="currentColor" stroke="none" d="M2 2h9v9H2zm11 0h9v9h-9zM2 13h9v9H2zm11 0h9v9h-9z"/>',
 down:'<path d="M12 3v17m-7-7 7 7 7-7"/>',
 external:'<path d="M5 19 19 5M6 5h13v13"/>',
 plus:'<path d="M4 12h16M12 4v16"/>',
 full:'<path d="M3 9V3h6m6 0h6v6m0 6v6h-6M9 21H3v-6"/>',
 pause:'<path stroke-width="4" d="M8 5v14m8-14v14"/>',
 play:'<path fill="currentColor" d="M6 4l14 8-14 8Z"/>',
 menu:'<path d="M2 8h20M2 16h20"/>'
};
const icon=key=>`<svg class="i-${key}" aria-hidden="true" viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">${paths[key]}</svg>`;
const brand=`<span class="brand"><img src="./assets/logo.png" alt="" width="36" height="36">Notch Island</span>`;
const github=`<a href="${repo}">GitHub ${icon('external')}</a>`;
const chapters=[
 ['tour','Music & capture','Music within reach.','Pause a song, skip a track or grab a screenshot from the same panel. Record a region or your whole screen with mic audio, system sound or both.','The island opens to music and capture tools, switches tabs, then folds away.'],
 ['find','Smart Clipboard','Search what you copied.','Search your clipboard by text or app. Pin a favorite, copy just the domain from a link or turn a hex color into RGB.','A search for “launch” finds a checklist. Typing # brings back two colors.'],
 ['shelf','File Shelf','Keep files close.','Drop files on the shelf, then drag them into another app. For a phone transfer, scan the QR code and approve the connection from your PC.','Three sample files on the shelf reveal their actions as the pointer moves over them.'],
 ['focus','Notes & timers','Set aside 25 minutes.','Jot down a task, start a focus timer and get back to work. Set a reminder for the things that can wait.','A 25-minute timer starts beside a launch checklist, pauses and resets.'],
 ['style','Personalization','Make it yours.','Switch between a notch and a floating capsule. Pick a color, change the size and see the result as you go.','Settings changes the shape and theme, then opens the holiday effects.']
];
function film(id,alt){
 const settings=id==='style',mini=id==='mini';
 return `<video muted playsinline loop preload="${mini?'auto':'none'}" width="${settings?1150:mini?380:890}" height="${settings?850:mini?106:id==='focus'?570:490}" aria-label="${alt}" poster="./assets/${id}.png" data-file="./assets/${id}.${settings?'mp4':'webm'}"></video>`;
}
const toggle=`<button type="button" class="toggle" aria-label="Pause video">${icon('pause')}${icon('play')}</button>`;
const nav=`<header><a href="#top">${brand}</a><nav id="nav" aria-label="Main"><a href="#features">Features</a><a href="#style">Customize</a><a href="#faq">FAQ</a>${github}</nav><a class="button" href="#download">${icon('windows')}Download</a><button type="button" class="menu" aria-label="Menu" aria-expanded="false" aria-controls="nav">${icon('menu')}</button></header>`;
function chapter([id,category,title,copy,alt],i){
 return `<section class="chapter ${id}" id="${id==='tour'?'features':id}" aria-labelledby="${id}-title">
 <div class="scene">
   <div class="aura" aria-hidden="true"></div>
   <div class="copy"><p class="label"><span>0${i+1}</span> ${category}</p>
   <h2 id="${id}-title">${title}</h2><p class="description">${copy}</p></div>
   <figure><div class="picture">${film(id,alt)}</div><figcaption>${toggle}<span>${id==='tour'?'App tour':category} <small>· 0:${['07','05','04','05','10'][i]}</small></span><button type="button" class="expand" aria-label="Expand ${category} video">${icon('full')}</button></figcaption></figure>
 </div></section>`;
}
const faq=`<section id="faq" class="faq"><div><h2>Good to know.</h2><a class="under" href="./guide.html">Getting started ${icon('external')}</a></div><div>${questions.map(([q,a])=>`<details><summary>${q} ${icon('plus')}</summary><p>${a}</p></details>`).join('')}</div></section>`;
const downloads=`<section id="download" class="download"><div class="sky"></div><div class="cta"><img src="./assets/logo.png" width="94" height="94" alt=""><h2>Get Notch Island.</h2>
${bundled?`<p>Version ${version} <span>·</span> Windows x64</p>
<a class="button" download href="${installer}">${icon('windows')}Download for Windows</a>`:`<a class="button" href="${installer}">Windows releases on GitHub ${icon('external')}</a>`}</div></section>`;
const footer=`<footer><a href="./index.html">${brand}</a><a href="./guide.html">Setup guide</a>${github}<a href="#top">Back to top ↑</a></footer>`;
const main=`<main id="main"><section class="opening"><div class="hero">
 <div class="sky"></div>${nav}
 <div class="hero-copy"><h1><span>Notch</span> <span>Island</span></h1>
 <p>Your dynamic island for Windows.</p>
 <a class="capsule" href="#features" aria-label="Watch the app tour">${film('mini','The folded Notch Island music visualizer.')}</a></div>
 <div class="corners"><a href="#features"><span>${icon('down')}</span>Scroll to explore</a><button class="motion" type="button">${icon('pause')}${icon('play')}<span>Pause motion</span></button></div>
 </div></section>
 <div class="chapters">${chapters.map(chapter).join('')}
 <aside class="steps" aria-label="Feature shortcuts">${chapters.map(([id,category])=>`<a href="#${id==='tour'?'features':id}" aria-label="${category}"><span>${category}</span></a>`).join('')}</aside></div>
 <p class="credit">Recorded in Notch Island ${version} with sample content.</p>
 ${faq}${downloads}</main>${footer}
 <dialog aria-label="Expanded app video"><button class="dismiss" type="button" aria-label="Close video">${icon('plus')}</button><div></div><p></p></dialog>`;
function inside(guide){
 return `<header><a href="./index.html">${brand}</a><a class="button" href="./index.html#download">Download ${icon('down')}</a></header>
 <main id="main" class="inside"><h1>${guide?'Getting started.':'Page not found.'}</h1>${guide?`
 <h2>Install Notch Island</h2><p>On Windows x64, run the <a ${bundled?'download':''} href="${installer}">installer</a> and follow the prompts. If you already use Island, quit it from the tray first. The installer will recognize your existing installation.</p>
 <p>Notch Island requires the Microsoft Edge WebView2 Runtime.</p>
 <h2>Open the island</h2><p>Move your pointer to the top of your screen or press <kbd>Ctrl + Alt + Space</kbd>. Click the pin to keep the panel open. Right-click the blue N in the tray to open Settings or quit.</p>
 <h2>Try the shortcuts</h2><p>Press <kbd>Alt + Shift + V</kbd> for the clipboard or <kbd>Ctrl + Alt + R</kbd> for screen recording. Change these in Settings under Hotkeys.</p>
 <h2>Connect a phone</h2><p>${questions[3][1]}</p>`:'<p>This link doesn’t lead to a page.</p>'}<a class="button" href="./index.html">Return home</a></main>${footer}`;
}
export function render(page,root){
 const home=page==='index',title=home?'Notch Island':page==='guide'?'Getting started | Notch Island':'Page not found | Notch Island';
 return `<!doctype html><html lang="en" id="top"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
 <title>${title}</title><meta property="og:site_name" content="Notch Island"><meta property="og:title" content="${title}">
 <meta name="description" content="Explore Notch Island for Windows. Control music, record your screen, search your clipboard and share files from the top of your desktop.">
 <link rel="icon" href="./assets/logo.png"><link rel="stylesheet" href="./site.css">
 ${home?'<link rel="preload" as="image" href="./assets/sky.webp">':''}
 ${root&&page!=='404'?`<link rel="canonical" href="${root}${home?'':'guide.html'}"><meta property="og:image" content="${root}assets/sky.webp">`:''}
 <script defer src="./island.js"></script></head><body><a class="skip" href="#main">Skip to content</a>${home?main:inside(page==='guide')}</body></html>`;
}
