// Run with node scripts/glod-cadence.cjs. Exercise the shipped renderer with a virtual display.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const source = fs.readFileSync(path.join(__dirname, '../crates/jarvis-app/mobile/glod.js'), 'utf8');
let callback, restart, frames, uploads, angle, displayedWidth;
let fullWeight=0, miniWeight=0;
const ctx = {
 createImageData: (w,h) => ({data:new Uint8ClampedArray(w*h*4)}),
 putImageData(image){
  uploads++;
  const pixels=image.data, size=Math.sqrt(pixels.length/4);
  assert.equal(pixels[3],0,'outer corner must be transparent');
  assert.equal(pixels[(size/2*size+size/2)*4+3],255,'black hole remains opaque');
  assert.ok(pixels[(Math.floor(size/6)*size+size/2)*4+3]<120,'outer halo must let the page through');
 }, rotate(value){angle=value; frames++},
 drawImage(image){
  displayedWidth=image.width;
  if(image.width===620)fullWeight+=this.globalAlpha;
  if(image.width===144)miniWeight+=this.globalAlpha;
 },
 clearRect(){}, save(){}, restore(){}, fillRect(){}, translate(){}, scale(){},
 beginPath(){}, arc(){}, fill(){}, stroke(){}
};
const canvas = {getContext:()=>ctx,style:{getPropertyValue:()=>''}};
const media = {matches:false,addEventListener(){}};
const document = {hidden:false,createElement:()=>({getContext:()=>ctx,toDataURL:()=>'data:image/png;base64,fixture'}),addEventListener:(_,fn)=>restart=fn};
const window = {};
vm.runInNewContext(source,{window,document,matchMedia:()=>media,MutationObserver:class {observe(){}},
 innerWidth:120,devicePixelRatio:1,cancelAnimationFrame(){},requestAnimationFrame:fn=>callback=fn});
function run(hz,mini,phase,speed,jitter=0) {
 const button={dataset:{phase},classList:{contains:()=>mini},style:{getPropertyValue:()=>''}};
 const poster = window.mountGlod(button,canvas);
 assert.equal(poster,'data:image/png;base64,fixture');
 frames=uploads=0;
 const start=performance.now();
 for(let i=0;i<=hz;i++) callback(1000+i*1000/hz-(i<hz && i%2 ? jitter : 0));
 console.log({hz,mini,phase,jitter,frames,uploads,ms:Math.round(performance.now()-start)});
 assert.equal(frames,Math.min(hz,120)+1);
 assert.ok(Math.abs(angle-(-.49+.037*Math.sin(speed*.39)))<1e-8);
 assert.ok(uploads<=42);
 document.hidden=true;callback(2100);document.hidden=false;restart();callback(20000);
 assert.ok(Math.abs(angle-(-.49+.037*Math.sin(speed*.39)))<1e-8);
 media.matches=true;const saved=frames;callback(20020);assert.equal(frames,saved);media.matches=false;
}
for(const mini of [false,true]) {
 run(120,mini,'Redo',1);
 // Alternating early frames model uneven callback delivery around 120 Hz.
 run(119,mini,'Analyserar',1.36,1);
 run(120,mini,'Talar',1.36,1.5);
 run(144,mini,'Söker',1.36,1.5);
 run(240,mini,'Arbetar',1.36);
 run(60,mini,'Väntar på dig',.68);
}

// Keep the still image available for a hidden or reduced-motion page, but do
// not build the full desktop-sized projection or queue a frame in either case.
function visibility() {
 const pending = new Map(), allocated = [];
 let projected = 0, largeUploads = 0, mini = true;
 // The disk computes one polar angle per projected point. Counting the work
 // is stable on busy machines where timing a JS frame is not.
 const math = Object.create(Math);
 math.atan2 = (y,x) => { projected++; return Math.atan2(y,x) };
 let sequence = 0, onMotion, onVisibility, onButton;
 const media = {matches:true, addEventListener:(_,fn)=>onMotion=fn};
 const surface = {...ctx, putImageData(image) {
  if(image.data.length===620*620*4)largeUploads++;
  ctx.putImageData(image);
 }, createImageData(w,h) {
  allocated.push(w);
  return ctx.createImageData(w,h);
 }};
 const doc = {hidden:false,
  createElement:()=>({getContext:()=>surface,toDataURL:()=>'data:image/png;base64,fixture'}),
  addEventListener:(_,fn)=>onVisibility=fn
 };
 const window = {};
 vm.runInNewContext(source,{window,document:doc,Math:math,matchMedia:()=>media,
  MutationObserver:class {constructor(fn){onButton=fn} observe(){}},
  innerWidth:390,devicePixelRatio:3,
  cancelAnimationFrame:id=>pending.delete(id),
  requestAnimationFrame:fn=>{pending.set(++sequence,fn); return sequence}
 });
 const button={hidden:false,dataset:{phase:'Redo'},classList:{contains:()=>mini}};
 const poster=window.mountGlod(button,canvas);
 assert.equal(poster,'data:image/png;base64,fixture');
 assert.ok(canvas.style.backgroundImage.includes(poster));
 console.log({reducedMotion:true,allocated,pending:pending.size});
 assert.ok(allocated.every(size=>size<=144),'reduced motion should only prepare a still thumbnail');
 assert.equal(pending.size,0);
 button.hidden=true; onButton();
 media.matches=false; onMotion();
 assert.equal(pending.size,0,'hidden avatar should stay suspended');
 button.hidden=false; onButton();
 assert.equal(pending.size,1);
 const step=now=>{const batch=[...pending.values()];pending.clear();for(const draw of batch)draw(now)};
 step(1200);step(1210);
 assert.ok(allocated.every(size=>size<=144),'mini avatar should not allocate the large projection');
 const before=angle;
 doc.hidden=true; onVisibility();
 assert.equal(pending.size,0,'hidden page should cancel animation immediately');
 doc.hidden=false; onVisibility();step(50000);
 assert.equal(angle,before,'resuming must not advance by the time asleep');
 media.matches=true; onMotion();
 assert.equal(pending.size,0);
 assert.ok(canvas.style.backgroundImage.includes(poster));
 mini=false; media.matches=false; onMotion();
 let peak=0, burst=0, blended=0, previousWeight=0, sharpenedAt;
 for(let i=0;i<120;i++){
  const before=largeUploads;
  if(i===99)button.dataset.phase='Arbetar';
  projected=0;
  fullWeight=miniWeight=0;
  step(50100+i*1000/120);
  assert.ok(Math.abs(fullWeight+miniWeight-1)<1e-8,'the core should retain full coverage');
  assert.ok(fullWeight>=previousWeight-1e-8,'detail dropped while sharpening');
  if(fullWeight>.01 && fullWeight<.99)blended++;
  if(fullWeight===1 && sharpenedAt===undefined)sharpenedAt=i;
  previousWeight=fullWeight;
  peak=Math.max(peak,projected);
  burst=Math.max(burst,largeUploads-before);
 }
 console.log({peakProjectionPointsPerFrame:peak,largeUploads,burst,blended,sharpenedAt});
 assert.ok(sharpenedAt<=72,'the full disk should appear in the first 600 ms at 120 Hz');
 assert.ok(blended>=5,'the high-resolution disk should fade in smoothly');
 assert.equal(previousWeight,1,'the full disk should reach full opacity');
 assert.equal(burst,1,'avoid back-to-back full disk renders on startup or state changes');
 assert.ok(peak>0 && peak<=620*32,'preparing the large avatar monopolized a single frame');
 assert.ok(largeUploads>=8 && largeUploads<=32,'large avatar never caught up to its full quality');
 let blurry=0, measured=0, now=50100+119*1000/120;
 for(const hz of [59,85,120,60,30]){
  for(let i=0;i<hz;i++){
   displayedWidth=0;
   now+=1000/hz;
   step(now);
   if(displayedWidth){
    measured++;
    if(displayedWidth!==620)blurry++;
   }
  }
 }
 console.log({measured,blurry});
 assert.equal(measured,354,'no frame should be lost as refresh rates change');
 assert.equal(blurry,0,'a display refresh change should not drop back to the thumbnail');
}
visibility();

// A mobile browser can deny additional canvas backing stores under memory
// pressure. Stay on the animated thumbnail without retrying on every tick.
function unavailableSurface() {
 let denied=0, draws=0, pending;
 const doc={hidden:false, addEventListener(){}, createElement:()=>({
  getContext(){
   if(this.width===620){denied++;return null}
   return ctx;
  },
  toDataURL:()=>'data:image/png;base64,fixture'
 })};
 const window={};
 vm.runInNewContext(source,{window,document:doc,matchMedia:()=>media,
  MutationObserver:class {observe(){}},
  innerWidth:390,devicePixelRatio:3,cancelAnimationFrame(){},
  requestAnimationFrame:fn=>pending=fn
 });
 const button={hidden:false,dataset:{phase:'Redo'},classList:{contains:()=>false}};
 const poster=window.mountGlod(button,canvas);
 assert.equal(poster,'data:image/png;base64,fixture');
 for(let i=0;i<30;i++){
  displayedWidth=0;
  pending(1000+i*1000/120);
  if(displayedWidth===144)draws++;
 }
 console.log({denied,draws});
 assert.equal(denied,1,'avoid retrying large allocations on every frame');
 assert.equal(draws,30,'the small disk should stay animated');
}
unavailableSurface();
