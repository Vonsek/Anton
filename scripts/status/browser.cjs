// Read-only smoke test. Change responses only inside the test browser.
'use strict';
const assert=require('node:assert/strict');
const {join}=require('node:path');
const {chromium,webkit}=require('playwright');
const origin=new URL(process.argv[2]);
const output=process.argv[3];
if(!['http:','https:'].includes(origin.protocol) || !output) throw Error('Ange webbadress och mapp för bilder');

/** @param {import('playwright').Page} page @param {string} test */
async function fit(page,test) {
  const size=await page.evaluate(()=>[document.documentElement.scrollWidth,innerWidth]);
  assert.ok(size[0]<=size[1],test+' bredare än skärmen '+size.join('/'));
}

/** @param {import('playwright').Page} page @param {string} key */
async function installationSwap(page,key) {
  const {report}=await import('./status.mjs');
  const previous='a'.repeat(40),candidate='b'.repeat(40),at='2026-12-26T14:00:00Z';
  const events=['backup','build','profile','swap'].map((step,i)=>({
    step,ref:i?candidate:previous,at:new Date(Date.parse(at)+1000*(i+1)).toISOString(),note:'Verifierad'
  }));
  const proof={name:'Start',label:'Omstart',ref:previous,at};
  const version={name:'Installerad Windows-version',ref:'aaaaaaaa',detail:'Verifierad'};
  const before=report({
    work:{at,title:'Prov',text:'I testprofil.',next:'Upprepa.',active:false},
    desktop:{previous,candidate,events:events.slice(0,3)},versions:[version],
    plan:[{name:'App',items:['Start']}],history:[{at,text:'Körde prov.'}],
    checks:[{name:'Start',state:'pass',group:'App',detail:'Separat testprofil.'}],
    stability:{ref:previous,items:[proof]},
    run:{ref:previous,at,total:1,passed:1,failed:0,ignored:0,state:'ok'}
  });
  const installed=report({...before,desktop:{previous,candidate,events},versions:[{...version,ref:'bbbbbbbb'}]});
  const receipt=report({...installed,run:{...installed.run,ref:candidate,at:'2026-12-26T14:01:00Z'}});
  const retest={...proof,ref:candidate,at:'2026-12-26T14:02:00Z'};
  const route='**/report.json';
  /** @type {()=>void} */
  let releaseReceipt=()=>{throw Error('Missing receipt gate')};
  /** @type {Promise<void>} */
  const gate=new Promise(resolve=>{releaseReceipt=resolve});
  let current=before;
  await page.route(route,async request=>{
    const snapshot=current;
    if(snapshot===receipt) await gate;
    await request.fulfill({json:snapshot});
  });
  const refresh=page.locator('#refresh'),link=page.locator('#stabilityLink');
  const result=page.locator('#stabilityResult'),home=page.getByRole('link',{name:'Översikt'});
  const waiting=/0 av 1 godkända \(0 %\).*bbbbbbbb/;
  const passed=/1 av 1 godkända \(100 %\).*bbbbbbbb/;
  try {
    await refresh.click();
    await link.filter({hasText:/1 av 1 godkända \(100 %\).*aaaaaaaa/}).waitFor();
    current=installed;
    await refresh.click();
    await link.filter({hasText:waiting}).waitFor();
    assert.equal(await page.locator('#installedRef').textContent(),'bbbbbbbb');
    assert.equal(await page.locator('#runResults code').textContent(),'aaaaaaaa');
    const requested=page.waitForRequest(route);
    current=receipt;
    await refresh.click();
    await requested;
    await link.click();
    await result.waitFor();
    assert.equal(await refresh.getAttribute('aria-busy'),'true');
    assert.match(await result.innerText(),waiting);
    assert.match(await page.locator('#checks').innerText(),/Prova igen/);
    releaseReceipt();
    // A passing test run is independent of evidence for the selected requirement.
    await page.locator('#runResults code').filter({hasText:'bbbbbbbb'}).waitFor({state:'attached'});
    assert.match(await result.innerText(),waiting);
    await page.locator('#check-0 summary').click();
    assert.equal(await page.locator('#check-0 time').getAttribute('datetime'),at);
    await fit(page,key+' väntar på omprov');
    current=report({...receipt,stability:{ref:previous,items:[retest]}});
    await refresh.click();
    await result.filter({hasText:passed}).waitFor();
    assert.equal(await page.locator('#check-0 time').getAttribute('datetime'),retest.at);
    assert.doesNotMatch(await page.locator('#checks').innerText(),/Prova igen/);
    await home.click();
    await link.waitFor();
    assert.match(await link.innerText(),passed);
  } finally {
    releaseReceipt();
    await page.unroute(route);
  }
}

/** @param {import('playwright').Page} page @param {string} key */
async function run(page,key) {
  /** @type {string[]} */
  const errors=[];
  page.on('pageerror',error=>errors.push(error.message));
  const pending=page.waitForResponse(r=>r.url().endsWith('/report.json'));
  await page.goto(origin.href);
  const {report}=await import('./status.mjs');
  const initial=report(await (await pending).json());
  const title=page.locator('#title');
  await title.waitFor();
  assert.equal(await title.textContent(),initial.work.title);
  assert.equal(await page.locator('#primary h3').innerText(),'Huvudrapport','both contributors should be named in the current view');
  assert.equal(await page.locator('#peer h3').innerText(),'Medarbetare');
  assert.equal(await page.locator('#peerTitle').innerText(),initial.peer?.title??'Ingen rapport');
  await page.locator('#review').waitFor();
  assert.equal(await page.locator('#memoryEvidence').isVisible(),!!initial.comparison);
  assert.equal(await page.locator('#meaningEvidence').isVisible(),!!initial.meaning);
  if(initial.run) {
    assert.equal(await page.locator('#runBar').getAttribute('max'),String(initial.run.total));
    assert.equal(await page.locator('#runBar').getAttribute('value'),String(initial.run.counted));
  }
  await page.evaluate(()=>document.fonts.ready.then(()=>true));
  assert.equal(await page.locator('#segments button').count(),initial.checks.length);
  assert.equal(await page.locator('#score strong').textContent(),String(initial.checks.filter(c=>c.state==='pass').length));
  await fit(page,key);
  await page.screenshot({path:join(output,key+'.png'),fullPage:true});
  assert.equal(await page.locator('#swarm').isVisible(),!!initial.swarm);
  if(initial.swarm) {
    await page.goto(origin.href+'#oversikt/agenter');
    await page.locator('#swarm[open]').waitFor();
    assert.equal(await page.locator('#swarmAt').getAttribute('datetime'),initial.swarm.at);
    assert.deepEqual(await page.locator('#areas h3').allTextContents(),initial.swarm.areas.map(area=>area.name));
    assert.deepEqual(await page.locator('#areas p').allTextContents(),initial.swarm.areas.map(area=>area.work));
    await fit(page,key+' agentfördelning');
    await page.locator('#swarm').screenshot({path:join(output,key+'-agents.png')});
    await page.locator('#swarm summary').click();
  }
  assert.equal(await page.locator('#desktop').isVisible(),!!initial.desktop);
  if(initial.desktop) {
    await page.goto(origin.href+'#oversikt/app');
    await page.locator('#desktop[open]').waitFor();
    assert.equal(await page.locator('#installedRef').innerText(),initial.desktop.installed.slice(0,8));
    assert.equal(await page.locator('#desktopSteps li').count(),5);
    assert.equal(await page.locator('#desktopSteps li.observed').count(),initial.desktop.events.length);
    assert.deepEqual(await page.locator('#desktopSteps p').allTextContents(),initial.desktop.events.map(e=>e.note));
    await fit(page,key+' lokal app');
    await page.locator('#desktop').screenshot({path:join(output,key+'-install.png')});
    await page.locator('#desktop summary').click();
  }
  assert.equal(await page.locator('#digest').isVisible(),!!initial.digest);
  if(initial.digest) {
    await page.goto(origin.href+'#oversikt/nytt');
    await page.locator('#digest[open] h3').first().waitFor();
    assert.equal(await page.locator('#digestNote').textContent(),initial.digest.note);
    assert.equal(await page.locator('#digestAt').getAttribute('datetime'),initial.digest.at);
    assert.equal(await page.locator('#updates li').count(),initial.digest.items.length);
    await fit(page,key+' förbättringar');
    await page.locator('#digest').screenshot({path:join(output,key+'-digest.png')});
    const results=page.locator('#updates a[href="#oversikt/minne"]').first();
    if(initial.meaning && initial.digest.items.some(item=>item.section==='oversikt/minne')) {
      await results.click();
      await page.locator('#meaningEvidence[open] table').first().waitFor();
      await page.locator('#meaningEvidence summary').click();
      await page.goto(origin.href+'#oversikt/nytt');
    }
    await page.locator('#digest summary').click();
  }
  if(initial.comparison) {
    await page.locator('#memoryEvidence summary').click();
    assert.equal(await page.locator('#memoryEvidence table').count(),3);
    const table=await page.locator('#memoryEvidence table').first().innerText();
    assert.match(table,new RegExp(initial.comparison.base.slice(0,8)));
    assert.match(table,new RegExp(initial.comparison.ref.slice(0,8)));
    await fit(page,key+' jämförelse');
    await page.locator('#memoryEvidence').screenshot({path:join(output,key+'-comparison.png')});
    await page.locator('#memoryEvidence summary').click();
  }
  if(initial.meaning) {
    await page.goto(origin.href+'#oversikt/minne');
    await page.locator('#meaningEvidence[open] table').first().waitFor();
    const first=await page.locator('#meaningEvidence table').first().innerText();
    assert.ok(first.includes(initial.meaning.test.after.hits+' / 24'));
    assert.match(first,new RegExp(initial.meaning.ref.slice(0,8)));
    await fit(page,key+' omformuleringar');
    await page.locator('#meaningEvidence').screenshot({path:join(output,key+'-meaning.png')});
    await page.locator('#meaningEvidence summary').click();
  }
  if(initial.images.length){
    await page.getByRole('link',{name:'Bilder'}).click();
    assert.equal(await page.locator('#options button').count(),initial.images.length);
    for (const [i,name] of initial.images.entries()){
      await page.locator('#options button').nth(i).click();
      await page.locator('#image').evaluate(async image=>{
        if(!(image instanceof HTMLImageElement)) throw Error('Missing picture');
        await image.decode();
      });
      assert.equal(await page.locator('#original').getAttribute('href'),name);
      await fit(page,key+' bild '+i);
    }
    if(key.endsWith('-390')) await page.screenshot({path:join(output,key+'-images.png'),fullPage:true});
    await page.getByRole('link',{name:'Översikt'}).click();
  }
  await page.locator('#home:not([hidden])').waitFor();
  assert.equal(await page.locator('#stabilityLink').isVisible(),!!initial.stability);
  assert.equal(await page.locator('#takeoverLink').isVisible(),!!initial.handover);
  if(initial.handover) {
    const {names}=initial.handover;
    const basis=initial.checks.filter(row=>names.includes(row.name));
    await page.locator('#takeoverLink').click();
    await page.locator('#assessment').waitFor();
    assert.equal(new URL(page.url()).hash,'#prov/overlamning');
    assert.equal(await page.locator('#checkTitle').textContent(),'Kan Anton ta över?');
    assert.equal(await page.locator('#judgement').textContent(),initial.handover.text);
    assert.equal(await page.locator('#proposal').textContent(),initial.handover.next);
    assert.equal(await page.locator('#assessed').getAttribute('datetime'),initial.handover.at);
    const rows=page.locator('#checks details');
    assert.deepEqual((await rows.locator('summary span').allTextContents()).sort(),initial.handover.names.slice().sort());
    await fit(page,key+' överlämning');
    await page.locator('#tests').screenshot({path:join(output,key+'-handover.png')});
    await page.locator('#filters button').nth(1).click();
    assert.equal(await rows.count(),basis.filter(c=>c.state!=='pass').length);
    await page.locator('#allChecks').click();
    await page.locator('#assessment').waitFor({state:'hidden'});
    assert.equal(await rows.count(),initial.checks.length);
    await page.goto(origin.href+'#prov/overlamning');
    await page.locator('#assessment').waitFor();
    assert.equal(await rows.count(),basis.length);
    await page.getByRole('link',{name:'Översikt'}).click();
  }
  await page.locator('#segments button').nth(1).click();
  await page.locator('#check-1[open]').waitFor();
  await page.locator('#filters button').nth(1).click();
  assert.equal(await page.locator('#checks details').count(),initial.checks.filter(c=>c.state!=='pass').length);
  await fit(page,key+' kontroller');
  await page.getByRole('link',{name:'Arbetsplan'}).click();
  await page.locator('#planList summary').first().click();
  assert.equal(await page.locator('#planList li').count(),initial.plan.flatMap(g=>g.items).length);
  const entry=page.locator('#planList li summary').first();
  const marker=()=>entry.evaluate(el=>getComputedStyle(el,'::after').content);
  assert.match(await marker(),/\+/,'closed entries inside an open group must say they can expand');
  await entry.click();
  assert.match(await marker(),/−/);
  await entry.click();
  await fit(page,key+' mål');
  if(key.endsWith('-390')) await page.screenshot({path:join(output,key+'-goals.png'),fullPage:true});
  if(initial.past){
    await page.locator('#boardLink').click();
    await page.locator('#boardLink[aria-current="page"]').waitFor();
    const search=page.getByRole('searchbox',{name:'Sök i arbetsplanen'});
    assert.equal(await page.locator('#planList li').count(),initial.past.board.length);
    await search.fill('#42');
    assert.equal(await page.locator('#planList li').count(),1);
    await page.locator('#planList li summary').click();
    assert.match(await page.locator('#planList li details[open]').innerText(),/Minne/);
    await fit(page,key+' punkt');
    await page.locator('#stagesLink').click();
    await page.locator('#stagesLink[aria-current="page"]').waitFor();
    assert.equal(await page.locator('#planList li').count(),initial.past.stages.length);
    assert.equal(await search.inputValue(),'');
    await page.locator('#goalsLink').click();
    await page.locator('#goalsLink[aria-current="page"]').waitFor();
    await search.fill('G8');
    assert.equal(await page.locator('#planList li').count(),1);
    await page.locator('#planList li summary').click();
    assert.match(await page.locator('#planList li details[open]').innerText(),/enheter/);
    await fit(page,key+' mål med underlag');
  }
  const route='**/report.json';
  const ref='e'.repeat(40);
  const peer={...initial.work,at:new Date().toISOString(),active:true,title:'Söker fel ämne',ref};
  const review={ref,state:'changes',at:peer.at,detail:'Pröva även när namnet byts ut.'};
  const stale={...initial,work:{...initial.work,title:'Senaste rapport',at:'2020-01-01T10:00:00Z'}};
  const run={total:10,passed:3,failed:1,ignored:0,state:'running',at:stale.work.at,ref:'ab'.repeat(20)};
  const before={hits:1,correct:1,shown:2,missed:1,subject:1,workspace:0,forbidden:0};
  const after={...before,missed:0,subject:0,shown:1};
  const pair={questions:2,facts:2,before,after,gained:1,lost:1};
  const comparison={base:'a'.repeat(40),ref:'b'.repeat(40),at:peer.at,later:pair,near:pair,short:pair};
  const score={hits:1,quiet:4,extra:0,firstUs:1320,medianUs:880,maxUs:1400};
  const hold={...score,quiet:8,hits:21};
  const meaning={base:comparison.base,ref,at:peer.at,study:{before:score,after:score},test:{before:hold,after:{...hold,hits:19}}};
  const digest={at:peer.at,note:'Prov i testprofil',items:[{name:'Äldre källor',detail:'Öppna originalet.',section:'prov'}]};
  const swarm={at:peer.at,areas:[{name:'Tillgängliga',count:1,work:'Kan ta en ny uppgift.'},
    {name:'Granskning',count:2,work:'Väntar på testresultat.'}]};
  await page.route(route,r=>r.fulfill({json:{...stale,peer,review,run,comparison,meaning,digest,swarm}}));
  const updated=page.waitForResponse(r=>r.url().endsWith('/report.json'));
  if(!key.endsWith('-390')) await page.locator('#refresh').click();
  await updated;
  await page.getByRole('link',{name:'Översikt'}).click();
  await page.getByRole('heading',{name:'Senaste rapport'}).waitFor();
  assert.equal(await page.locator('#live').textContent(),'Senaste arbete');
  assert.equal(await page.locator('#time').getAttribute('datetime'),stale.work.at);
  assert.match(await page.locator('#time').innerText(),/dagar sedan$/);
  assert.match(await page.locator('#peerTime').innerText(),/nyss$/);
  assert.match(await page.locator('#swarmAt').innerText(),/nyss$/);
  assert.equal(await page.locator('#swarmTitle').textContent(),'Fördelning · 3 agenter');
  await page.locator('#swarm summary').click();
  assert.deepEqual(await page.locator('#areas strong').allTextContents(),['1 agent','2 agenter']);
  await fit(page,key+' tillgängliga och väntande agenter');
  assert.equal(await page.locator('#peerLive').textContent(),'Pågår nu');
  assert.equal(await page.locator('#peerTitle').textContent(),peer.title);
  assert.equal(await page.locator('#digestNote').textContent(),digest.note);
  assert.equal(await page.locator('#updates a').getAttribute('href'),'#prov');
  assert.equal(await page.locator('#runTitle').textContent(),'Väntar på nytt provbesked');
  assert.match(await page.locator('#runResults').textContent()??'',/abababab/);
  assert.equal(await page.locator('#run time').getAttribute('datetime'),run.at);
  assert.equal(await page.locator('#runBar').getAttribute('value'),'4');
  assert.match(await page.locator('#review').innerText(),/Pröva även/);
  assert.equal(await page.locator('#memoryEvidence').isVisible(),true,'comparison missing for a measured version');
  await page.locator('#memoryEvidence summary').click();
  assert.equal(await page.locator('#memoryEvidence table').count(),3);
  assert.match(await page.locator('#memoryEvidence table').first().innerText(),/bbbbbbbb/);
  assert.match(await page.locator('#memoryEvidence').innerText(),/Förlorade träffar\s+1/);
  await fit(page,key+' oförändrad summa');
  await page.locator('#meaningEvidence summary').click();
  assert.equal(await page.locator('#meaningEvidence table').count(),3);
  assert.match(await page.locator('#meaningEvidence table').first().innerText(),/21 \/ 24\s+19 \/ 24/);
  assert.match(await page.locator('#meaningEvidence table').last().innerText(),/0,88 ms/);
  await fit(page,key+' uppdaterad modell');
  await fit(page,key+' två rapportörer');
  await page.unroute(route);
  const checks=['pass','pass','pending'].map((state,i)=>({
    group:'Start',name:'Kontroll '+i,state,detail:'Separat testprofil.'
  }));
  const items=[
    {name:'Kontroll 0',label:'Omstart',ref,at:peer.at},
    {name:'Kontroll 1',label:'Återställning',ref:comparison.base,at:stale.work.at},
    {name:'Kontroll 2',label:'Avslut'}
  ];
  const scenario={...stale,checks,handover:null,stability:{ref,items}};
  await page.route(route,r=>r.fulfill({json:scenario}));
  await page.locator('#refresh').click();
  const stabilityLink=page.locator('#stabilityLink');
  await stabilityLink.filter({hasText:'Målversion eeeeeeee'}).waitFor();
  assert.match(await stabilityLink.innerText(),/1 av 3.*33 %/);
  await stabilityLink.click();
  await page.locator('#stability').waitFor();
  assert.equal(new URL(page.url()).hash,'#prov/stabilitet');
  assert.equal(await page.locator('#checks details').count(),3);
  assert.match(await page.locator('#checks').innerText(),/Prova igen/);
  await page.locator('#check-1 summary').click();
  assert.match(await page.locator('#check-1').innerText(),/aaaaaaaa/);
  assert.equal(await page.locator('#check-1 time').getAttribute('datetime'),stale.work.at);
  await fit(page,key+' stabilitetskrav');
  await page.locator('#tests').screenshot({path:join(output,key+'-stability.png')});
  await page.locator('#filters button').nth(1).click();
  assert.equal(await page.locator('#checks details').count(),2);
  assert.match(await page.locator('#stability').innerText(),/1 av 3.*33 %/);
  scenario.stability.ref='c'.repeat(40);
  await page.locator('#refresh').click();
  await page.locator('#stability').filter({hasText:'0 av 3'}).waitFor();
  assert.equal(await page.locator('#checks details').count(),3);
  await page.locator('#allChecks').click();
  await page.locator('#stability').waitFor({state:'hidden'});
  assert.equal(await page.locator('#checks .pass').count(),2);
  await page.getByRole('link',{name:'Översikt'}).click();
  await page.locator('#legend button').first().click();
  await page.locator('#tests').waitFor();
  await page.getByRole('link',{name:'Översikt'}).click();
  assert.match(await stabilityLink.innerText(),/0 av 3.*0 %/);
  await stabilityLink.click();
  await page.locator('#stability').waitFor();
  await page.unroute(route);
  await page.route(route,r=>r.fulfill({json:{...scenario,stability:null}}));
  await page.locator('#refresh').click();
  await page.locator('#stability').waitFor({state:'hidden'});
  assert.match(await page.locator('#checks').innerText(),/Underlag saknas/);
  assert.equal(await page.locator('#checks details').count(),0);
  await page.getByRole('link',{name:'Översikt'}).click();
  await page.unroute(route);
  await installationSwap(page,key);
  const earlier={...swarm,at:stale.work.at};
  const reading={...review,state:'reading'};
  await page.route(route,r=>r.fulfill({json:{...stale,peer,review:{...reading,at:stale.work.at},swarm:earlier}}));
  await page.locator('#refresh').click();
  await page.locator('#verdict[data-result="reported"]').waitFor();
  assert.equal(await page.locator('#verdict').innerText(),'Granskning rapporterad');
  assert.match(await page.locator('#reviewTime').innerText(),/dagar sedan$/);
  assert.equal(await page.locator('#swarmTitle').textContent(),'Tidigare fördelning · 3 agenter');
  assert.equal(await page.locator('#swarmAt').getAttribute('datetime'),earlier.at);
  assert.match(await page.locator('#swarmAt').innerText(),/dagar sedan$/);
  await fit(page,key+' tidigare fördelning');
  await page.unroute(route);
  await page.route(route,r=>r.fulfill({json:{...stale,peer,review:reading,swarm}}));
  await page.locator('#refresh').click();
  await page.locator('#verdict[data-result="reading"]').waitFor();
  assert.equal(await page.locator('#verdict').innerText(),'Pågående granskning');
  assert.equal(await page.locator('#reviewTime').getAttribute('datetime'),reading.at);
  assert.equal(await page.locator('#swarmTitle').textContent(),'Fördelning · 3 agenter');
  await page.unroute(route);
  await page.route(route,r=>r.fulfill({status:503,body:'service unavailable'}));
  await page.locator('#refresh').click();
  await page.getByRole('alert').waitFor();
  assert.equal(await title.textContent(),'Senaste rapport');
  assert.equal(await page.locator('#peerLive').textContent(),'Senaste arbete');
  assert.equal(await page.locator('#verdict').innerText(),'Granskning rapporterad');
  assert.equal(await page.locator('#reviewTime').getAttribute('datetime'),reading.at);
  assert.equal(await page.locator('#swarmTitle').textContent(),'Tidigare fördelning · 3 agenter');
  await page.unroute(route);
  await page.route(route,r=>r.fulfill({json:{...initial,peer:{...peer,ref:'f'.repeat(40),active:false},review,comparison:null,meaning:null,swarm:null}}));
  await page.locator('#refresh').click();
  await page.getByRole('alert').waitFor({state:'hidden'});
  assert.doesNotMatch(await page.locator('#review').innerText(),/Pröva även/);
  assert.equal(await page.locator('#memoryEvidence').isVisible(),false);
  assert.equal(await page.locator('#meaningEvidence').isVisible(),false);
  assert.equal(await page.locator('#swarm').isVisible(),false);
  assert.equal(await page.locator('#areas li').count(),0);
  assert.equal(await page.locator('#peerLive').textContent(),'Senaste arbete');
  await page.unroute(route);
  await page.locator('#refresh').click();
  await page.getByRole('alert').waitFor({state:'hidden'});
  assert.notEqual(await title.textContent(),'Senaste rapport');
  assert.deepEqual(errors,[]);
}

async function main(){
  const failures=[];
  for(const engine of [chromium,webkit]){
    const browser=await engine.launch(engine===chromium?{channel:'chrome',chromiumSandbox:true}:{});
    try {
      for(const width of [390,1440,320,768]){
        const key=engine.name()+'-'+width;
        const page=await browser.newPage({locale:'sv-SE',viewport:{width,height:900},isMobile:width<768,
          hasTouch:width<768,reducedMotion:width===320?'reduce':'no-preference'});
        page.setDefaultTimeout(16000);
        try {
          await run(page,key);
          console.log('PASS',key);
        } catch(error) {
          failures.push(key);
          console.error('FAIL',key,error);
        } finally {await page.close()}
      }
    } finally {await browser.close()}
  }
  assert.deepEqual(failures,[]);
}
main().catch(error=>{console.error(error);process.exitCode=1});
