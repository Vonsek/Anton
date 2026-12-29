import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, mkdtempSync, writeFileSync, readdirSync, utimesSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { parsePlan, publish } from './publish.mjs';
import { current, goalCount, totals, report, selectChecks, milliseconds } from './status.mjs';
import { listen } from './serve.mjs';

const at = '2026-12-26T14:00:00.000Z';
const now = Date.parse(at);
const check = {group:'Samtal', name:'Ett prov', state:'pass', detail:'Notering'};
const entry = {at, title:'Kartans vyer', text:'Testar innehållet.', next:'Mät uppdateringen.', active:true};
const sample = {
  work:entry, versions:[{name:'I drift', ref:'101abc', detail:'Enligt rapport'}],
  history:[{at, text:'Visade en karta.'}], checks:[check],
  plan:[{name:'Minne', items:['Ordna källor']}]
};

test('agent assignments have their own date and count available and waiting agents once',()=>{
  const areas=[
    {name:'Granskning',count:3,work:'Läser ändringar.'},
    {name:'Prov',count:2,work:'Väntar på testresultat.'},
    {name:'Tillgängliga',count:1,work:'Kan ta en ny uppgift.'}
  ];
  const swarm={at:'2026-12-26T12:00:00Z',areas};
  assert.equal(report(sample).swarm,null);
  const clean=report({...sample,swarm:{...swarm,total:99,active:true,private:'skip',
    areas:areas.map(area=>({...area,path:'skip'}))}});
  assert.deepEqual(clean.swarm,{...swarm,total:6});
  assert.deepEqual(report(clean).swarm,clean.swarm);
  assert.equal(clean.work.at,at);
});

test('agent counts cannot include duplicate areas, unsafe totals or private notes',()=>{
  const area={name:'Minne',count:1,work:'Granskar sökningen.'};
  const swarm={at,areas:[area]};
  for(const change of [{at:'2026-12-26T14:00:00'},{areas:[]},
    {areas:[area,{...area,name:'  minne '}]},
    {areas:[area,{...area,name:'Kartor',count:Number.MAX_SAFE_INTEGER}]},
    ...[{count:-1},{count:1.5},{count:'2'},{name:''},{work:'R:/privat/plan'},{work:''}]
      .map(edit=>({areas:[{...area,...edit}]}))]) {
    assert.throws(()=>report({...sample,swarm:{...swarm,...change}}));
  }
});

test('a prepared Windows build stays separate from a file replacement and a startup check',()=>{
  const previous='a'.repeat(40), candidate='b'.repeat(40);
  const events=['backup','build','profile','swap','startup'].map((step,i)=>({
    step,ref:i===0?previous:candidate,at:new Date(now+i*5000).toISOString(),note:'Verifierat i kopian.'
  }));
  const desktop={previous,candidate,events};
  /** @param {string} ref */
  const withInstalled=ref=>({...sample,versions:[{...sample.versions[0],name:'Installerad Windows-version',ref:ref.slice(0,8)}]});
  assert.equal(report(sample).desktop,null);
  for(let n=1;n<=events.length;n++) {
    const active=n>=4?candidate:previous;
    const saved=events.slice(0,n);
    const snapshot=report({...withInstalled(active),desktop:{...desktop,path:'private',events:saved.map(e=>({...e,path:'private'}))}});
    assert.deepEqual(snapshot.desktop,{...desktop,events:saved,installed:active});
    assert.deepEqual(report(snapshot).desktop,snapshot.desktop);
    assert.throws(()=>report({...withInstalled(active===previous?candidate:previous),desktop:{...desktop,events:saved}}));
  }
  const installed=withInstalled(candidate);
  for(const broken of [
    {previous:candidate}, {candidate:'bb'}, {events:[]}, {events:events.slice(1)},
    {events:[events[0],events[1],events[3],events[4]]}, {events:[...events,events[4]]},
    {events:events.map((e,i)=>i===1?{...e,ref:previous}:e)},
    {events:events.map((e,i)=>i===4?{...e,at}:e)},
    {events:events.map((e,i)=>i===2?{...e,note:'R:\\private\\person'}:e)}
  ]) assert.throws(()=>report({...installed,desktop:{...desktop,...broken}}));
});

test('observation age updates from the same timestamp and respects Swedish time units',async()=>{
  const {observedAge}=await import('./status.mjs');
  assert.equal(observedAge(at,now-60001),'kontrollera klockan');
  assert.equal(observedAge(at,now-60000),'nyss');
  assert.equal(observedAge(at,now+59999),'nyss');
  assert.equal(observedAge(at,now+60000),'1 minut sedan');
  assert.equal(observedAge(at,now+599999),'9 minuter sedan');
  assert.equal(observedAge(at,now+600000),'10 minuter sedan');
  assert.equal(observedAge(at,now+60*60000),'1 timme sedan');
  assert.equal(observedAge(at,now+68*60000),'1 h 8 min sedan');
  assert.equal(observedAge(at,now+120*60000),'2 timmar sedan');
  assert.equal(observedAge(at,now+121*60000),'2 h 1 min sedan');
  assert.equal(observedAge(at,now+86400000),'1 dag sedan');
  assert.equal(observedAge(at,now+2*86400000),'2 dagar sedan');
});

test('only an ongoing review ages, independently of the work reports',async()=>{
  const {reviewState}=await import('./status.mjs');
  const ref='c'.repeat(40);
  const input={...sample,peer:{...entry,ref},review:{ref,at,state:'reading',detail:'Läser ändringen.'}};
  const {review}=report(input);
  assert.ok(review);
  assert.equal(reviewState(review,now+599999,false),'reading');
  assert.equal(reviewState(review,now+600000,false),'reported');
  assert.equal(reviewState(review,now,true),'reported');
  assert.equal(reviewState(review,now-60001,false),'reported');
  assert.equal(reviewState(review,now,false),'reading');
  for(const state of ['verified','changes','declined']) {
    const saved=report({...input,review:{...input.review,state}}).review;
    assert.ok(saved);
    assert.equal(reviewState(saved,now+600000,true),state);
  }
});

test('a stale snapshot, bad clock or stopped session never claims ongoing work', () => {
  assert.equal(current(entry,now),true);
  assert.equal(current(entry,now+10*60*1000),false);
  assert.equal(current(entry,now-120000),false);
  assert.equal(current({...entry,active:false},now),false);
});

test('the takeover view refers to existing checks and cannot give them its own results',()=>{
  const second={...check,name:'Avbrott',state:'fail'};
  const basis={...sample,checks:[check,second]};
  const handover={at,text:'Behöver stöd.',next:'Jämför ett nytt arbete.',names:['Avbrott']};
  assert.equal(report(basis).handover,null);
  const view=report({...basis,handover:{...handover,state:'pass',ignored:'private'}});
  assert.deepEqual(view.handover,handover);
  assert.deepEqual(report(view).handover,handover);
  assert.equal(view.checks[1].state,'fail');
  assert.deepEqual(selectChecks(view.checks,'all',handover.names),[second]);
  assert.deepEqual(selectChecks(view.checks,'open',handover.names),[second]);
  assert.deepEqual(selectChecks(view.checks,'pass',handover.names),[]);
  assert.deepEqual(selectChecks(view.checks,'all'),basis.checks);
  for(const bad of [{names:[]},{names:['Saknas']},{names:['Avbrott','Avbrott']},
    {text:'C:/privat/plan'},{next:'https://example.org'},{at:'igår'}]){
    assert.throws(()=>report({...basis,handover:{...handover,...bad}}));
  }
  const ambiguous=[second,{...second,group:'Annat'}];
  assert.throws(()=>report({...basis,checks:ambiguous,handover}));
});

test('a dated digest keeps only public notes and only points to known sections',()=>{
  const item={name:'Nya samband',detail:'Äldre meddelanden går att hitta.',section:'bilder'};
  const digest={at,note:'Enbart i lokalt prov.',items:[item]};
  assert.equal(report(sample).digest,null);
  const clean=report({...sample,digest:{...digest,private:'skip',items:[{...item,path:'skip'}]}});
  assert.deepEqual(clean.digest,digest);
  assert.deepEqual(report(clean).digest,digest);
  for(const bad of [{items:[]},{at:'26/12'},{note:'C:/privat/plan'},{items:[item,item]},
    {items:[{...item,section:'okand'}]},{items:[{...item,section:'//other.site'}]},
    {items:[{...item,detail:'https://example.org'}]}]) {
    assert.throws(()=>report({...sample,digest:{...digest,...bad}}));
  }
});

test('one check counts once and partial evidence is not passed', () => {
  /** @type {import('./status.mjs').State[]} */
  const states=['pass','partial','pending','fail'];
  const cases = states.map((state,i)=>({...check,name:'Kontroll '+i,state}));
  assert.deepEqual(totals(cases),{pass:1,partial:1,pending:1,fail:1,all:4});
  assert.equal(totals([]).all,0);
  assert.deepEqual(selectChecks(cases,'open'),cases.slice(1));
  assert.deepEqual(selectChecks(cases,'fail'),cases.slice(3));
  assert.equal(totals(report(sample).checks).all,1);
  assert.equal(goalCount(report(sample).plan),1);
  assert.throws(()=>report({...sample,checks:[check,check]}));
});

test('show microseconds as Swedish milliseconds without rounding to zero',()=>{
  assert.equal(milliseconds(880),'0,88 ms');
  assert.equal(milliseconds(5),'0,005 ms');
  assert.equal(milliseconds(508988),'508,988 ms');
});

test('only checked paraphrase totals cross into the page',()=>{
  const score={hits:6,quiet:4,extra:1,firstUs:1320,medianUs:610,maxUs:700,secret:'never publish'};
  const pair={before:score,after:score};
  const hold={...score,quiet:8,hits:21};
  const meaning={base:'a'.repeat(40),ref:'b'.repeat(40),at,study:pair,test:{before:hold,after:hold}};
  const out=report({...sample,meaning});
  assert.equal(out.meaning?.test.after.hits,21);
  assert.equal(out.meaning?.study.before.hits,6);
  assert.doesNotMatch(JSON.stringify(out),/never publish/);
  assert.equal(report(sample).meaning,null);
  for (const change of [{base:'test'},{test:null},{study:meaning.test},
    {study:{...pair,before:{...score,quiet:1,extra:0}}},
    {test:{...pair,after:{...hold,hits:25}}}]) {
    assert.throws(()=>report({...sample,meaning:{...meaning,...change}}));
  }
});

test('a memory comparison keeps its own two revisions and transmits counts only',()=>{
  const before={hits:1,correct:1,shown:2,missed:1,subject:1,workspace:0,forbidden:0,private:'a message'};
  const after={...before,missed:0,subject:0,correct:1,shown:1};
  const group={questions:2,facts:2,before,after,gained:1,lost:1,source:'a message'};
  const comparison={at,base:'a'.repeat(40),ref:'b'.repeat(40),later:group,near:group,short:group};
  const input={...sample,comparison,peer:{...entry,ref:'c'.repeat(40)}};
  const first=report(input);
  assert.equal(first.comparison?.ref,comparison.ref);
  assert.equal(first.comparison?.later.lost,1);
  assert.equal(first.comparison?.later.gained,1);
  assert.doesNotMatch(JSON.stringify(first),/a message/);
  assert.equal(report(sample).comparison,null);
  for (const change of [{base:'test'},{base:comparison.ref},{short:null},{later:{...group,lost:0}},
    {near:{...group,after:{...after,correct:3}}},{near:{...group,after:{...after,hits:-1}}}]) {
    assert.throws(()=>report({...input,comparison:{...comparison,...change}}));
  }
});

test('whole plan includes every section, independently of check results', () => {
  const markdown = readFileSync(join(import.meta.dirname,'../../docs/plan/anton.md'),'utf8');
  const plan = parsePlan(markdown);
  assert.equal(plan.length,6);
  assert.equal(goalCount(plan),34);
  assert.equal(plan.flatMap(section=>section.items).length,34);
  assert.equal(plan[0].name,'Autopilot');
  assert.deepEqual(plan.map(group=>group.name),[
    'Autopilot','Minne och omdöme','Datorn','iPhone','Överblick och röst','Självförbättring'
  ]);
  assert.match(plan[5].items[3],/godkännande/);
  assert.deepEqual(parsePlan('## Ett\r\n- [x] Ett mål\r\n- [ ] Ännu ett'),[{name:'Ett',items:['Ett mål','Ännu ett']}]);
});

test('omit unknown fields at every level and reject invalid evidence or private paths', () => {
  const untrusted = {...sample, id:'omit-this',work:{...entry,raw:'omit-this'},checks:[{...check,transcript:'omit-this'}]};
  assert.doesNotMatch(JSON.stringify(report(untrusted)),/omit-this/);
  for (const change of [{name:''},{detail:'Z:\\data\\file'},{state:'ok'}]) {
    assert.throws(()=>report({...sample,checks:[{...check,...change}]}));
  }
  for(const change of [{at:'bad'},{active:'true'}]) assert.throws(()=>report({...sample,work:{...entry,...change}}));
});

test('publish only site assets, keep the previous data on failure, refuse unknown files', () => {
  const folder=mkdtempSync(join(tmpdir(),'anton-status-test-'));
  publish(sample,folder);
  const html=readFileSync(join(folder,'index.html'),'utf8');
  assert.match(html,/<h3>Huvudrapport<\/h3>/);
  assert.match(html,/<h3>Medarbetare<\/h3>/);
  assert.doesNotMatch(html+readFileSync(join(folder,'page.mjs'),'utf8'),/Tailscale|Antigravity|Codex/i);
  const target=join(folder,'report.json');
  const first=readFileSync(target,'utf8');
  assert.equal(JSON.parse(first).plan.length,6);
  assert.equal(readdirSync(folder).some(name=>name.endsWith('.mjs')&&name!=='status.mjs'&&name!=='page.mjs'),false);
  assert.throws(()=>publish({...sample,history:[{at:'invalid'}]},folder));
  assert.equal(readFileSync(target,'utf8'),first);
  writeFileSync(join(folder,'notes.txt'),'private');
  assert.throws(()=>publish(sample,folder));
});

test('serve the dedicated view from loopback and pick up a new report without restart', async t=>{
  const dir=mkdtempSync(join(tmpdir(),'anton-status-view-'));
  publish(sample,dir);
  const receipt=join(mkdtempSync(join(tmpdir(),'anton-status-run-')),'log');
  writeFileSync(receipt,'private text\n8 tests, 2 passed under the guard, 2 parts for the rest\n');
  const server=listen(dir,0,receipt);
  t.after(()=>server.close());
  await new Promise((resolve,reject)=>server.once('listening',resolve).once('error',reject));
  const address=server.address();
  if(!address || typeof address==='string') throw Error('Expected TCP');
  assert.equal(address.address,'127.0.0.1');
  const base='http://127.0.0.1:'+address.port;
  assert.match(await (await fetch(base)).text(),/Anton · Projektstatus/);
  const first=await fetch(base+'/report.json');
  assert.equal(first.headers.get('cache-control'),'no-store');
  const body=await first.json();
  assert.equal(body.work.title,entry.title);
  assert.equal(body.run.passed,2);
  assert.doesNotMatch(JSON.stringify(body),/private text/);
  writeFileSync(receipt,'8 tests, 2 passed under the guard, 2 parts for the rest\nOK: 7 passed, 0 failed, 1 ignored of 8 tests in 10 s\n');
  publish({...sample,work:{...entry,title:'Nytt läge'}},dir);
  assert.equal((await (await fetch(base+'/report.json')).json()).work.title,'Nytt läge');
  assert.equal((await fetch(base+'/report.json',{method:'POST'})).status,405);
  const picture='111-minneskarta-mork.png';
  writeFileSync(join(dir,picture),readFileSync(join(dir,'glod-poster.png')));
  publish({...sample,images:['notes.txt']},dir);
  const snapshot=await (await fetch(base+'/report.json')).json();
  assert.equal(report(snapshot).run?.counted,8);
  assert.equal(report(snapshot).run?.state,'ok');
  assert.deepEqual(snapshot.images,[picture]);
  assert.equal((await fetch(base+'/'+picture)).headers.get('content-type'),'image/png');
  const phone='mobile-webkit-sv.png';
  writeFileSync(join(dir,phone),readFileSync(join(dir,'glod-poster.png')));
  publish(sample,dir);
  assert.deepEqual((await (await fetch(base+'/report.json')).json()).images,[picture,phone]);
  assert.equal((await fetch(base+'/'+phone)).headers.get('content-type'),'image/png');
  assert.deepEqual(report({...snapshot,images:['notes.txt',picture,picture]}).images,[picture]);
  writeFileSync(join(dir,'notes.txt'),'private');
  assert.equal((await fetch(base+'/notes.txt')).status,404);
});

test('a second writer has a separate clock and cannot approve their own commit', async t=>{
  const dir=mkdtempSync(join(tmpdir(),'anton-status-together-'));
  const partner=join(mkdtempSync(join(tmpdir(),'anton-status-peer-')),'peer.json');
  const ref='c'.repeat(40);
  const work={...entry,ref,title:'Ordning på träffarna'};
  const review={at,ref,state:'verified',detail:'Testade den frysta versionen.'};
  publish({...sample,review},dir);
  const server=listen(dir,0,undefined,partner);
  t.after(()=>server.close());
  await new Promise((resolve,reject)=>server.once('listening',resolve).once('error',reject));
  const address=server.address();
  if(!address || typeof address==='string') throw Error('Expected TCP');
  const base='http://127.0.0.1:'+address.port;
  const get=async()=>report(await (await fetch(base+'/report.json')).json());
  assert.equal((await get()).peer,null);
  assert.equal((await get()).review,null);
  writeFileSync(partner,'\uFEFF'+JSON.stringify({...work,checks:[],log:'omit-this',review:{state:'declined'}}));
  const response=await (await fetch(base+'/report.json')).text();
  assert.doesNotMatch(response,/omit-this|declined/);
  const both=report(JSON.parse(response));
  assert.deepEqual(both.peer,work);
  assert.equal(both.work.title,entry.title);
  assert.equal(both.checks.length,1);
  assert.deepEqual(both.review,review);
  assert.equal((await fetch(base+'/peer.json')).status,404);
  writeFileSync(partner,JSON.stringify({...work,ref:'d'.repeat(40),active:false,review:{...review,ref:'d'.repeat(40)}}));
  const newer=await get();
  assert.equal(newer.review,null,'the new commit has not been reviewed');
  assert.equal(newer.peer?.active,false);
  for (const body of ['{','a'.repeat(9000),...[
    {ref:'HEAD'},{title:'a'.repeat(49)},{active:1},{at:'söndag'},{text:'Z:\\private\\user'},{next:'https://test.invalid'}
  ].map(edit=>JSON.stringify({...work,...edit}))]) {
    writeFileSync(partner,body);
    const snapshot=await get();
    assert.equal(snapshot.work.title,entry.title);
    assert.equal(snapshot.peer,null);
    assert.equal(snapshot.peerProblem,true);
    assert.equal(snapshot.review,null);
  }
  writeFileSync(partner,JSON.stringify(work));
  assert.deepEqual((await get()).review,review);
  publish(sample,dir);
  assert.equal((await get()).review,null);
});

test('a stale partial receipt has an independent timestamp and its own revision', async t=>{
  const dir=mkdtempSync(join(tmpdir(),'anton-status-aged-'));
  publish({...sample,versions:[{...sample.versions[0],ref:'deadbeef'}]},dir);
  const receipt=join(mkdtempSync(join(tmpdir(),'anton-status-counter-')),'log');
  const rev='a5'.repeat(20);
  const partial='8 tests, 2 passed under the guard, 2 parts for the rest\n';
  writeFileSync(receipt,partial);
  writeFileSync(receipt+'.revision',rev+'\n');
  utimesSync(receipt,new Date(at),new Date(at));
  const server=listen(dir,0,receipt);
  t.after(()=>server.close());
  await new Promise((resolve,reject)=>server.once('listening',resolve).once('error',reject));
  const address=server.address();
  if(!address || typeof address==='string') throw Error('Expected TCP');
  const get=async()=>report(await (await fetch('http://127.0.0.1:'+address.port+'/report.json')).json()).run;
  const run=await get();
  assert.ok(run);
  assert.equal(run.at,at);
  assert.equal(run.ref,rev);
  assert.equal(run.counted,2);
  const {runState}=await import('./status.mjs');
  assert.equal(runState(run,now+599999,false),'running');
  assert.equal(runState(run,now+600000,false),'waiting');
  assert.equal(runState(run,now,true),'waiting');
  writeFileSync(receipt+'.revision','not a revision');
  writeFileSync(receipt,partial+'OK: 7 passed, 0 failed, 1 ignored of 8 tests in 10 s\n');
  const finished=await get();
  assert.ok(finished);
  assert.equal(finished.ref,undefined);
  assert.equal(runState(finished,now+600000,true),'ok');
  assert.equal(runState({...run,state:'failed'},now+600000,true),'failed');
});
