// Retakes the README screenshots from the browser preview of the UI (sample data in ui/mock.js).
// Run from anywhere: node docs/screenshots/make_screenshots.js [search,status,quick,legacy,actions,light,settings,run,hidden,pills,git]
// Uses docs/promo/src/stagehook.js for the 1998 spreadsheet; needs Playwright with Chromium.
const {chromium}=require('playwright');
const path=require('path');
const ROOT=path.resolve(__dirname,'../..');
const UI='file://'+ROOT+'/crates/seek-app/ui/';
const OUT=(n)=>path.join(__dirname,n);
const W=1100,H=760;
const wait=(ms)=>new Promise(r=>setTimeout(r,ms));
(async()=>{
 const b=await chromium.launch();
 const page=async(url,{w=W,h=H,light=false}={})=>{const c=await b.newContext({viewport:{width:w,height:h},deviceScaleFactor:2,colorScheme:light?'light':'dark'});await c.addInitScript('window.__seekShots=1');await c.addInitScript({path:path.join(ROOT,'docs/promo/src/stagehook.js')});const p=await c.newPage();await p.goto(UI+url);await p.evaluate(()=>document.fonts.ready);await wait(400);return p;};
 const type=async(p,s)=>{await p.click('#q');await p.keyboard.press('ControlOrMeta+A');await p.keyboard.press('Backspace');await wait(150);await p.keyboard.type(s,{delay:40});await wait(500);};
 const only=process.argv[2];
 const run=(n)=>!only||only.split(',').includes(n);
 if(run('search')){const p=await page('index.html');await type(p,'inv');await p.screenshot({path:OUT('search.jpg'),type:'jpeg',quality:90});}
 if(run('status')){const p=await page('index.html?indexing=1&update=1');await type(p,'inv');const r=await p.$eval('.panel',e=>{const b=e.getBoundingClientRect();return {x:b.x-24,y:b.y-24,width:b.width+48,height:226};});await p.screenshot({path:OUT('status.jpg'),type:'jpeg',quality:90,clip:r});}
 if(run('quick')){const p=await page('index.html');await type(p,'template');await p.keyboard.press('ArrowDown');await p.keyboard.press('ArrowUp');await wait(200);await p.keyboard.press('Space');await wait(800);await p.screenshot({path:OUT('quick-look.jpg'),type:'jpeg',quality:90});}
 if(run('legacy')){const p=await page('index.html');await type(p,'budget 1998');await p.keyboard.press('ArrowDown');await p.keyboard.press('ArrowUp');await wait(200);await p.keyboard.press('Space');await wait(800);await p.screenshot({path:OUT('old-office.jpg'),type:'jpeg',quality:90});}
 if(run('actions')){const p=await page('index.html');await type(p,'in');await p.keyboard.press('Control+g');await p.keyboard.press('Control+g');await wait(300);await p.keyboard.press('ArrowDown');await p.keyboard.press('ArrowDown');await wait(300);await p.keyboard.press('Shift+F10');await wait(400);await p.screenshot({path:OUT('actions.jpg'),type:'jpeg',quality:90});}
 if(run('light')){const p=await page('index.html');await p.evaluate(()=>document.documentElement.dataset.theme='light');await type(p,'invoice');await p.screenshot({path:OUT('light.jpg'),type:'jpeg',quality:90});}
 if(run('settings')){const p=await page('settings.html',{w:1280,h:920});await wait(300);const i=await p.$$('.info');let pick=null;for(const e of i){const t=await e.getAttribute('data-tip');if(/network/i.test(t||'')){pick=e;}}if(pick){await pick.hover();await wait(300);}await p.screenshot({path:OUT('settings.jpg'),type:'jpeg',quality:90});}
 if(run('run')){const p=await page('index.html');await type(p,'setup');await p.keyboard.press('ArrowDown');await p.keyboard.press('ArrowUp');await wait(200);await p.keyboard.press('Enter');await wait(500);await p.screenshot({path:OUT('run.jpg'),type:'jpeg',quality:90});}
 if(run('hidden')){const p=await page('index.html');await type(p,'invoic');await p.screenshot({path:OUT('hidden.jpg'),type:'jpeg',quality:90});}
 if(run('pills')){const p=await page('index.html');await type(p,'inv backup ');await p.evaluate(()=>{const s=document.querySelectorAll('.qw select')[1];s.value='Exclude';s.dispatchEvent(new Event('change'));});await wait(500);await p.screenshot({path:OUT('pills.jpg'),type:'jpeg',quality:90});}
 if(run('git')){const p=await page('index.html');await type(p,'.git');await p.keyboard.press('ArrowDown');await p.keyboard.press('ArrowUp');await wait(200);await p.keyboard.press('Space');await wait(800);await p.screenshot({path:OUT('git.jpg'),type:'jpeg',quality:90});}
 await b.close();})();
