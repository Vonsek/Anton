// Run with node scripts/glod-cadence.cjs. Exercise the shipped renderer with a virtual display.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const source = fs.readFileSync(path.join(__dirname, '../crates/jarvis-app/mobile/glod.js'), 'utf8');
let callback, restart, frames, uploads, angle;
const ctx = {
 createImageData: (w,h) => ({data:new Uint8ClampedArray(w*h*4)}),
 putImageData(image){
  uploads++;
  const pixels=image.data, size=Math.sqrt(pixels.length/4);
  assert.equal(pixels[3],0,'outer corner must be transparent');
  assert.equal(pixels[(size/2*size+size/2)*4+3],255,'black hole remains opaque');
  assert.ok(pixels[(Math.floor(size/6)*size+size/2)*4+3]<120,'outer halo must let the page through');
 }, rotate(value){angle=value; frames++},
 drawImage(){}, clearRect(){}, save(){}, restore(){}, fillRect(){}, translate(){}, scale(){},
 beginPath(){}, arc(){}, fill(){}, stroke(){}
};
const canvas = {getContext:()=>ctx,style:{getPropertyValue:()=>''}};
const media = {matches:false,addEventListener(){}};
const document = {hidden:false,createElement:()=>({getContext:()=>ctx,toDataURL:()=>'data:image/png;base64,fixture'}),addEventListener:(_,fn)=>restart=fn};
const window = {};
vm.runInNewContext(source,{window,document,matchMedia:()=>media,MutationObserver:class {observe(){}},
 innerWidth:120,devicePixelRatio:1,cancelAnimationFrame(){},requestAnimationFrame:fn=>callback=fn});
function run(hz,mini,phase,speed) {
 const button={dataset:{phase},classList:{contains:()=>mini},style:{getPropertyValue:()=>''}};
 const poster = window.mountGlod(button,canvas);
 assert.equal(poster,'data:image/png;base64,fixture');
 frames=uploads=0;
 const start=performance.now();
 for(let i=0;i<=hz;i++) callback(1000+i*1000/hz);
 console.log({hz,mini,phase,frames,uploads,ms:Math.round(performance.now()-start)});
 assert.equal(frames,Math.min(hz,120)+1);
 assert.ok(Math.abs(angle-(-.49+.037*Math.sin(speed*.39)))<1e-8);
 assert.ok(uploads<=42);
 document.hidden=true;callback(2100);document.hidden=false;restart();callback(20000);
 assert.ok(Math.abs(angle-(-.49+.037*Math.sin(speed*.39)))<1e-8);
 media.matches=true;const saved=frames;callback(20020);assert.equal(frames,saved);media.matches=false;
}
for(const mini of [false,true]) {
 run(120,mini,'Redo',1);
 run(240,mini,'Arbetar',1.36);
 run(60,mini,'Väntar på dig',.68);
}
