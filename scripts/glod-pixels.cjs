// Optional offline check. With Playwright, Chrome and WebKit installed, run
// node scripts/glod-pixels.cjs. The clock is synthetic. Canvas pixels are real.
'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { chromium, webkit } = require('playwright');
const source = fs.readFileSync(path.join(__dirname, '../crates/jarvis-app/mobile/glod.js'), 'utf8');

/** @param {import('playwright').Browser} browser @param {boolean} reduced */
async function measure(browser, reduced) {
 const page = await browser.newPage({
  viewport:{width:390,height:844}, deviceScaleFactor:3, isMobile:true,
  hasTouch:true, offline:true, reducedMotion:reduced?'reduce':'no-preference'
 });
 try {
  await page.setContent('<meta name="viewport" content="width=device-width, initial-scale=1"><button hidden><canvas></canvas></button>');
  await page.addScriptTag({content:source});
  return await page.evaluate(async reduced => {
   const orb = document.querySelector('button'), canvas = document.querySelector('canvas');
   const ctx = canvas.getContext('2d');
   if (!ctx) throw Error('A real 2D context is required');
   /** @type {Map<number, FrameRequestCallback>} */
   const pending = new Map();
   let id = 0;
   window.requestAnimationFrame = draw => {pending.set(++id,draw); return id};
   window.cancelAnimationFrame = key => pending.delete(key);
   /** @param {number} now */
   const tick = now => {
    const batch = [...pending.values()];
    pending.clear();
    for (const draw of batch) draw(now);
   };
   orb.dataset.phase = 'Redo';
   const start = performance.now();
   const poster = window.mountGlod(orb,canvas);
   const mountMs = performance.now()-start;
   const hidden = pending.size;
   orb.hidden = false;
   await Promise.resolve(); // Let the button's MutationObserver resume animation.
   if (reduced) return {mountMs,hidden,pending:pending.size,still:!!poster && canvas.style.backgroundImage.includes(poster)};

   let time = 1000;
   tick(time);
   /** @param {string} phase @param {number} [jitter] */
   function sample(phase, jitter=0) {
    orb.dataset.phase = phase;
    const rows = new Set(), times = [];
    for (let i=1;i<=120;i++) {
     const before = performance.now();
     tick(time+i*1000/120-(i%2?jitter:0));
     times.push(performance.now()-before);
     const row = ctx.getImageData(0,Math.floor(canvas.height*.48),canvas.width,1).data;
     let hash = 0;
     for (let j=0;j<row.length;j++) hash = (Math.imul(31,hash)+row[j])>>>0;
     rows.add(hash);
    }
    time += 1000;
    const w=canvas.width, h=canvas.height;
    /** @param {number} x @param {number} y */
    const alpha = (x,y) => ctx.getImageData(x,y,1,1).data[3];
    return {width:w,distinct:rows.size,corner:alpha(0,0),core:alpha(w/2,h/2),halo:alpha(w/2,h*.11),
     p95Ms:times.sort((a,b)=>a-b)[Math.ceil(times.length*.95)-1]};
   }
   const first = sample('Redo'), steady = sample('Redo',1), active = sample('Arbetar');
   orb.classList.add('mini');
   const mini = sample('Talar',1);
   orb.hidden = true;
   await Promise.resolve();
   return {mountMs,hidden,pending:pending.size,first,steady,active,mini};
  },reduced);
 } finally {
  await page.close();
 }
}

(async () => {
 for (const engine of [chromium,webkit]) {
  const browser = await engine.launch(engine===chromium?{channel:'chrome',chromiumSandbox:true}:{});
  try {
   const reduced = await measure(browser,true);
   const live = await measure(browser,false);
   console.log(engine.name(),{reduced,live});
   assert.equal(reduced.still,true,'reduced motion should show the transparent poster');
   assert.equal(reduced.pending,0,'reduced motion should not animate');
   assert.equal(live.hidden,0,'the hidden button should start suspended');
   assert.equal(live.pending,0,'hiding the button should stop the animation');
   for (const key of ['first','steady','active','mini']) {
    const frame = live[key];
    assert.equal(frame.width,key==='mini'?144:620);
    assert.equal(frame.distinct,120,key+' must update on each of 120 virtual display ticks');
    assert.equal(frame.corner,0,'the corner must remain transparent');
    assert.equal(frame.core,255,'the pupil must remain opaque');
    assert.ok(frame.halo>0 && frame.halo<120,'the halo must blend with the page');
   }
  } finally {
   await browser.close();
  }
 }
})().catch(error => {console.error(error);process.exitCode=1});
