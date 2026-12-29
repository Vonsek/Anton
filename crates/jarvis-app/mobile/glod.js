'use strict';
// Glöd projection from the approved design. Both direct and lensed light move.
(() => {
const profile={name:'Glöd',angle:-.49,tilt:.082,arc:1.128,width:.73,band:.67,curve:.01,heat:.93,green:.852,blue:.34,cloud:1.48,rate:1.22,bend:.09};
// A looping field of turbulent plasma. Long structures follow the flow,
// short eddies disturb the edges. Both dimensions wrap continuously.
function plasmaField(){
 let seed=873;
 const field=new Float32Array(512*512);
 const column=new Uint16Array(512),neighbor=new Uint16Array(512),blend=new Float64Array(512);
 for(const [w,h,amount] of [[9,14,.46],[17,28,.32],[33,61,.31],[52,126,.25],[94,256,.19],[196,512,.115],[380,512,.084]]){
  const grid=new Float32Array(w*h);
  for(let i=0;i<grid.length;i++){
   seed=(Math.imul(seed,1664525)+1013904223)>>>0;
   grid[i]=(seed/2147483648-1)*amount;
  }
  // The interpolation weights for one octave are identical on every row.
  for(let x=0;x<512;x++){
   const u=x*w/512,i=Math.floor(u);
   column[x]=i;
   neighbor[x]=(i+1)%w;
   blend[x]=(u-i)**2*(3-2*(u-i));
  }
  for(let y=0;y<512;y++){
   const v=y*h/512,j=Math.floor(v),b=(v-j)**2*(3-2*(v-j));
   const row=j*w,nextRow=((j+1)%h)*w;
   for(let x=0;x<512;x++){
    const i=column[x],a=blend[x],next=neighbor[x];
    field[y*512+x]+=((1-a)*grid[row+i]+a*grid[row+next])*(1-b)+((1-a)*grid[nextRow+i]+a*grid[nextRow+next])*b
   }
  }
 }
 const gas=new Float32Array(512*512);
 for(let i=0;i<gas.length;i++){
  const x=i&511,y=i>>9;
  const q=field[i],eddy=field[((y+73)&511)*512+((x+231)&511)];
  const curl=field[((y+Math.floor(34*q))&511)*512+((x+Math.floor(27*eddy))&511)];
  const fine=field[((y*3+Math.floor(18*eddy+8*curl))&511)*512+((x*2+Math.floor(16*q))&511)];
  const n=.84*q+.41*curl+.32*fine+.23*field[(y*6&511)*512+x];
  gas[i]=Math.tanh(n*2.35)
 }
 return gas
}
const flowField=plasmaField();

/** @param {number} size */
function horizonImage(size){
 // Two reusable surfaces share the same projection tables and pixel buffer.
 const surfaces=[];
 for(let i=0;i<2;i++){
  const surface=document.createElement('canvas');
  surface.width=surface.height=size;
  const ctx=surface.getContext('2d',{alpha:true});
  if(!ctx)return null;
  surfaces.push({surface,ctx});
 }
 const buffer=surfaces[0].ctx.createImageData(size,size);
 const pixels=new Uint32Array(buffer.data.buffer);

 const length=pixels.length;
 const light=new Float32Array(length),gas=new Float32Array(length),speed=new Float32Array(length);
 const second=new Int32Array(length),drift=new Float32Array(length),back=new Float32Array(length),cold=new Uint8Array(length);
 const address=new Int32Array(length),angle=new Uint16Array(length),radial=new Uint16Array(length);
 const first=new Int32Array(size),last=new Int32Array(size);
 const {abs,sqrt,cos,sin,PI,min,max,exp,atan2}=Math;
 const sq=(/** @type {number} */ x)=>x*x;
 const gauss=(/** @type {number} */ x)=>exp(-x*x);
 const radius=size*.183;
 // Project a direct image of the disk in front and two curved images of
 // its far side behind the rim. Cache the light paths, not animation frames.
 let prepared=0;
 // Budget by points, since rows near the center are much wider. The
 // thumbnail animates the same scene while the full projection catches up.
 /** @param {number} budget */
 function prepare(budget){
  let points=0;
  while(prepared<size&&points<budget){
   const j=prepared++;
   const y=(j+.5-size*.5)/radius;
   const reach=sqrt(max(0,1-sq(y/2.63)))*2.71;
   first[j]=max(0,Math.floor(size/2-radius*reach));
   last[j]=size-first[j];
   points+=last[j]-first[j];
   for(let i=first[j];i<last[j];i++){
    const x=(i+.5-size*.5)/radius,k=i+j*size;
    const r=sqrt(x*x+y*y),a=atan2(y,x);
    const screen=y-profile.tilt+profile.curve*x*x+.012*x;
    const focus=gauss(x/2.35);
    const lift=profile.bend*gauss((y-.065)/.39);
    const arc=(r-profile.arc-lift+.049*sin(a)-.008*cos(3*a))/(profile.width*(1+.09*sin(a*3)));
    const path=screen/((1+.102*x*x)*profile.band);
    const seam=gauss((r-.976)/max(.0046,.72/radius));
    const ringSide=(1-.46*min(1,max(0,y*2.4)))*(1-.76*gauss((y-.088)/.269))*(1-.12*x);
    const width=arc<0?.064:.112;
    const lens=(1.32*gauss(arc/width)+.34*gauss((arc-.07)/.21))*ringSide;
    const radialDust=.156*gauss((arc-.198)/.25)*ringSide;
    const band=(1.51*gauss(path/.056)+.56*gauss(path/.153)+.258*gauss((path-.102)/.256))*focus;
    const direct=band*(.3+.82*gauss((x-.45)/1.88));
    const veil=.104*gauss((r-1.11)/.49)+.124*gauss(screen/.42)*focus+.11*gauss((r-.973)/.038);
    const lensed=lens+radialDust;
    const cool=1/(1+(r/1.055)**32);
    const depth=direct+lensed;
    const falloff=gauss(max(abs(x)-1.76,0)/.56)*min(1,max(0,(2.57-r)*2));
    const fog=gauss(y/1.82)*gauss(x/2.1)*.021;
    light[k]=((depth+veil)*profile.heat+fog+seam*1.71)*falloff;
    cold[k]=Math.round(255*cool*min(1,max(0,1.035-1.16*direct-seam)));
    gas[k]=falloff*direct*profile.cloud*(.41+.36*min(1,abs(path)*6));
    back[k]=falloff*(lensed*(.44+.27*min(1,abs(arc)*6))+radialDust*.23+.014*gauss((r-1.34)/.29))*profile.cloud;
    // Blend both images in the crossing instead of switching texture coordinates.
    const u=x*105+6*cos(x*2.7+path*4);
    const v=path*264+3*sin(u*.041+13*path)+2*cos(u*.074-path*19);
    address[k]=((Math.floor(v)&511)<<9)+(Math.floor(u)&511);
    speed[k]=-46-8*cos(path*9)+4*path;
    const az=a*1024/(2*PI);
    const orbit=arc*322+2.7*sin(a*7+18*arc)+2*cos(a*14-arc*12);
    second[k]=((Math.floor(orbit)&511)<<9)+(Math.floor(az)&511);
    drift[k]=48+7*cos(arc*9)-3*arc;
    angle[k]=Math.floor((a+PI)*511/(2*PI));
    radial[k]=min(511,Math.floor(r*180))
   }
  }
 }
 const tone=new Uint32Array(4096);
 const shine=new Float32Array(512),wave=new Float32Array(512);
 for(let i=0;i<tone.length;i++){
  const e=i/950;
  const r=255*(1-exp(-e*2.67));
  const g=255*(1-exp(-e*profile.green));
  const b=255*(1-exp(-e*profile.blue));
  // Canvas accepts straight RGBA. Cache one coverage ramp for all samples.
  const alpha=min(255,Math.ceil(max(r,g,b)));
  const gain=alpha?255/alpha:0;
  tone[i]=(alpha<<24)|(min(255,b*gain)<<16)|(min(255,g*gain)<<8)|min(255,r*gain)
 }
 /** @param {number} t @param {number} scan @param {number} intake
  * @param {number} power @param {number} start @param {number} end */
 function render(t,scan,intake,power,start,end){
  if(start===0)for(let i=0;i<512;i++){
   const a=PI*(i/256-1),r=i/180;
   shine[i]=1+.084*cos(a*3-t*1.27)+.05*sin(a*7-t*.92)+scan*.98*gauss(sin(a-2.27*t)*4)+.32*power;
   wave[i]=.21*intake*gauss((r-1.28-.28*cos(9*r+t*3.1))/.073)
  }
  const local=(t*profile.rate)%8;
  const phase=local-4,other=phase+(phase<0?4:-4);
  const cross=.5-.5*cos(local*PI*.25);
  for(let y=start;y<end;y++){
   const rowEnd=y*size+last[y];
   for(let k=y*size+first[y];k<rowEnd;k++){
    const offset=phase*speed[k]+1024,low=offset|0,frac=offset-low;
    const pos=address[k]+low;
    const row=address[k]&~511;
    const value=flowField[row+(pos&511)];
    const noise=value+frac*(flowField[row+((pos+1)&511)]-value);
    const offset2=phase*drift[k]+1024,lo=offset2|0,idx=second[k]+lo,base=second[k]&~511;
    const value2=flowField[base+(idx&511)];
    const arcNoise=value2+(offset2-lo)*(flowField[base+((idx+1)&511)]-value2);
    // Cross-fade two moving samples to stop shear from stretching the clouds indefinitely.
    const dA=other*speed[k]+1024,dB=other*drift[k]+1024;
    const ia=address[k]+(dA|0),ib=second[k]+(dB|0);
    const p0=flowField[row+(ia&511)],p1=flowField[base+(ib&511)];
    const front=p0+(dA-(dA|0))*(flowField[row+((ia+1)&511)]-p0);
    const rear=p1+(dB-(dB|0))*(flowField[base+((ib+1)&511)]-p1);
    const ray=shine[angle[k]],f=min(radial[k]*.009,1);
    const mist=gas[k]*(front+cross*(noise-front))+back[k]*(rear+cross*(arcNoise-rear));
    const e=max(.139*light[k],light[k]+mist)*(1+f*(ray-1))+wave[radial[k]];
    const color=tone[min(4095,max(0,e*950|0))];
    if(!cold[k]&&radial[k]>177)pixels[k]=color;
    else{
     const u=cold[k]/255;
     const coverage=(color>>>24)/255;
     const r=(color&255)*coverage,g=((color>>>8)&255)*coverage,b=((color>>>16)&255)*coverage;
     const sky=255*(e/(.56+e))*(.47+.53*min(1,radial[k]/161));
     const rr=r+(.59*sky-r)*u,gg=g+(.73*sky-g)*u,bb=b+(.83*sky-b)*u;
     const alpha=radial[k]<=177?255:min(255,Math.ceil(max(rr,gg,bb)));
     const scale=alpha?255/alpha:0;
     pixels[k]=(alpha<<24)|(min(255,bb*scale)<<16)|(min(255,gg*scale)<<8)|min(255,rr*scale)
    }
   }
  }
 }
 // Prepare the next 30 Hz source image over several display ticks. Wait
 // until its slot is no longer visible before replacing either surface.
 const ready=[-1,-1];
 let target=-1,row=0,sampleTime=0;
 function publish(){
  const slot=target%2;
  surfaces[slot].ctx.putImageData(buffer,0,0);
  ready[slot]=target++;
  row=0;
 }
 /** @param {number} t @param {number} rate @param {number} scan
  * @param {number} intake @param {number} power @param {number} elapsed
  * @param {number} position @param {number} index */
 function advance(t,rate,scan,intake,power,elapsed,position,index){
  if(target<index+1){
   target=index+2;
   row=0;
  }
  const published=row===size&&target===index+1;
  if(published)publish();
  if(row<size){
   // Budget work by ticks remaining before this sample is needed.
   // Fixed thirds or halves drift on variable-rate displays.
   const until=target-1-position;
   const slices=min(3,max(1,Math.ceil(until/max(.25,elapsed*30)-1e-8)));
   const end=min(size,row+Math.ceil((size-row)/slices));
   if(row===0)sampleTime=t+(target-position)*rate*max(1/30,elapsed);
   render(sampleTime,scan,intake,power,row,end);
   row=end;
  }
  if(!published&&row===size&&(target===index+1||ready[target%2]!==target-2))publish();
  return ready[index%2]===index&&ready[(index+1)%2]===index+1;
 }
 let previous=-1,previousState='';
 /** @param {CanvasRenderingContext2D} output @param {number} t
  * @param {number} rate @param {string} state @param {number} scan
  * @param {number} intake @param {number} power @param {number} [elapsed]
  * @param {number} [clock] @param {number} [opacity] */
 return function composite(output,t,rate,state,scan,intake,power,elapsed=0,clock=0,opacity=1){
  if(prepared<size){
   prepare(size<=144 ? size*size : min(18000,max(6000,elapsed*720000)));
   if(prepared<size)return false;
  }
  const step=rate/30,position=size<=144?t/step:clock,index=Math.floor(position);
  const current=surfaces[index%2],next=surfaces[(index+1)%2];
  if(size>144){
   if(!advance(t,rate,scan,intake,power,elapsed,position,index))return false;
  }else if(previous!==index||previousState!==state){
   if(previous+1!==index||previousState!==state){
    render(index*step,scan,intake,power,0,size);
    current.ctx.putImageData(buffer,0,0);
   }
   render((index+1)*step,scan,intake,power,0,size);
   next.ctx.putImageData(buffer,0,0);
   previous=index;previousState=state;
  }
  output.globalAlpha=opacity*(1-(position-index));
  output.drawImage(current.surface,-.5,-.5,1,1);
  output.globalCompositeOperation="lighter";
  output.globalAlpha=opacity*(position-index);
  output.drawImage(next.surface,-.5,-.5,1,1);
  output.globalAlpha=1;
  output.globalCompositeOperation="source-over";
  return true;
 }
}

// Keep one timeline as the same button moves from the landing page to the chat.
/** @param {HTMLButtonElement} button @param {HTMLCanvasElement} canvas */
window.mountGlod = (button,canvas) => {
 const ctx=canvas.getContext('2d',{alpha:true});
 if(!ctx)return;
 const media=matchMedia('(prefers-reduced-motion: reduce)');
 const size=Math.min(620,Math.ceil(innerWidth*devicePixelRatio));
 const small=horizonImage(144);
 if(!small)return;
 // A denied large canvas leaves the animated thumbnail available. Keep
 // null distinct from undefined to avoid retrying allocations every tick.
 /** @type {ReturnType<typeof horizonImage> | undefined} */
 let large;
 let detail=0;
 // Reuse the transparent renderer for still thumbnails and reduced motion.
 const still=document.createElement('canvas');
 still.width=144;still.height=115;
 const paint=still.getContext('2d',{alpha:true});
 if(!paint)return;
 paint.save();paint.translate(72,57.5);paint.rotate(profile.angle);paint.scale(144,144);
 small(paint,0,1,'Redo',0,0,0);
 paint.restore();
 const poster=still.toDataURL();
 const sparks=Array.from({length:192},(_,i)=>[i*2.39996,0.27+(i*0.15391)%0.18]);
 const period=1000/120;
 let t=0,clock=0,last=null,due=0;
 /** @param {number} now */
 function draw(now){
  if(document.hidden||button.hidden||media.matches){last=null;return;}
  pending=requestAnimationFrame(draw);
  // Small timestamp jitter must not halve the cadence on a 119–120 Hz
  // display. Keep the next deadline on the same 120 Hz grid.
  if(now+period*.25<due)return;
  due=(last===null||now-due>=period?now:due)+period;
  const mini=button.classList.contains('mini');
  const phase=button.dataset.phase||'Redo';
  const speed=phase==='Redo'?1:phase==='Väntar på dig'?.68:1.36;
  const elapsed=last===null?0:Math.min(.1,(now-last)/1000);
  t+=elapsed*speed;
  // No display tick can present more than one new source image. Keep the
  // physical animation time independent of this upload limit.
  clock+=Math.min(1,elapsed*30);
  if(Math.abs(clock-Math.round(clock))<1e-8)clock=Math.round(clock);
  last=now;
  const width=mini?144:size;
  if(canvas.width!==width){canvas.width=width;canvas.height=Math.round(.8*width)}
  const power=phase==='Talar'?.36+.26*Math.sin(t*13):Math.max(0,Number(canvas.style.getPropertyValue('--power')||1)-1)*6;
  const scan=phase==='Analyserar'||phase==='Söker'?.62:0;
  canvas.style.backgroundImage="none";
  ctx.clearRect(0,0,width,canvas.height);
  ctx.save();ctx.translate(width/2,canvas.height/2);
  ctx.rotate(profile.angle+.037*Math.sin(t*.39));
  ctx.scale(width,width*(1+.043*Math.sin(.54*t)));
  const intake=phase==='Arbetar'?.7:0;
  if(!mini){
   if(large===undefined)large=horizonImage(size);
   const opacity=Math.min(1,detail+elapsed/.1);
   detail=large?.(ctx,t,speed,phase,scan,intake,power,elapsed,clock,opacity)?opacity:0;
  }
  if(mini||detail<1){
   // Mix transparent light in premultiplied space so the pupil stays dark
   // while the first high-resolution samples sharpen over 100 ms.
   if(!mini&&detail>0)ctx.globalCompositeOperation="lighter";
   small(ctx,t,speed,phase,scan,intake,power,elapsed,clock,mini?1:1-detail);
  }
  if(!mini){
   ctx.fillStyle='rgba(218,220,246,.27)';
   for(const [a,r] of sparks)ctx.fillRect(r*Math.cos(a+t*.003),r*Math.sin(a+t*.003),.002,.002);
   ctx.translate(-.335+.03*Math.sin(t*.126),-.153+.028*Math.cos(t*.27));
   ctx.fillStyle='#090a0d';ctx.beginPath();ctx.arc(0,0,.009,0,Math.PI*2);ctx.fill();
   ctx.beginPath();ctx.arc(0,0,.009,-1.03,1.48);ctx.lineWidth=.0013;ctx.strokeStyle='#edb882';ctx.stroke();
  }
  ctx.restore();
 }
 let pending;
 function restart(){
  cancelAnimationFrame(pending);last=null;due=0;
  if(media.matches){
   ctx.clearRect(0,0,canvas.width,canvas.height);
   canvas.style.backgroundImage='url("'+poster+'")';
   return;
  }
  if(!document.hidden&&!button.hidden)pending=requestAnimationFrame(draw);
 }
 new MutationObserver(restart).observe(button,{attributes:true,attributeFilter:['hidden']});
 document.addEventListener('visibilitychange',restart);
 media.addEventListener('change',restart);
 restart();
 return poster;
};
})();
