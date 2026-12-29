// Playwright regression checks for the paired web companion. No live host or profile.
'use strict';
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const path = require('node:path');
const {chromium, webkit} = require('playwright');

/** @param {string} file */
const read = file => readFileSync(path.resolve(__dirname, '..', file), 'utf8');
const html = read('crates/jarvis-app/mobile/index.html').replace('{{WORDS}}', () => read('locales/translations.json'));
const child = 'anton-direct-1a2b3c';
/** @typedef {{id:string,text:string,removed:boolean,map_source?:boolean,replaced?:string}} Saved */
/** @typedef {{id:string,from:string,to:string,at:number,text:string,saved?:Saved[]}} ChatMessage */

/** @param {import('playwright').Page} page @param {boolean} swedish @param {() => void} receive */
async function checkFilters(page, swedish, receive) {
  const map = page.locator('#memory-map'), points = map.locator('.map-point');
  const search = map.getByRole('searchbox',{name:swedish?'Sök i kartan':'Search the map'});
  const only = map.getByRole('button',{name:swedish?'Bara minnen':'Only memories'});
  await only.click();
  assert.equal(await only.getAttribute('aria-pressed'),'true');
  assert.deepEqual(await points.evaluateAll(nodes => nodes.map(n => n.dataset.id)),['one']);
  await only.click();
  assert.equal(await points.count(),2);
  for (const hidden of ['Old preference','Forgotten','File details','Reply body']) {
    await search.fill(hidden);
    assert.equal(await points.count(),0);
    assert.equal(await map.locator('[role="status"]').count(),1);
  }
  await search.fill('tEA');
  assert.deepEqual(await map.locator('.map-note').allTextContents(),['Tea <b>only</b>']);
  await search.press('ArrowLeft');
  receive();
  assert.equal(await page.evaluate(async () => {
    const active = document.activeElement;
    await poll();
    return active === document.activeElement && active.selectionStart === 2;
  }),true);
  assert.equal(await search.inputValue(),'tEA');
  assert.equal(await points.count(),1);
  assert.ok(await map.evaluate(el => el.scrollWidth <= el.clientWidth));
  await search.fill('');
  assert.equal(await points.count(),3);
  await only.click();
  await search.fill('tEA');
}

/** @param {import('playwright').Page} page */
async function fixture(page) {
  const saved = [{id:'a',text:'Tea <b>only</b>',replaced:'Old preference',removed:false,map_source:true},
    {id:'b',text:'Forgotten',removed:true,map_source:false}];
  const first = {id:'one',from:'user',to:'Anton',at:1,text:'Tea    <b>only</b>\nCurrent\nAlso current\nForgotten\nFile details',saved};
  const second = {id:'two',from:'Anton',to:'user',at:2,text:'Reply body'};
  const childMessage = {id:'child-one',from:'user',to:'Anton',at:3,text:'Tea   with lemon',
    saved:[{id:'child-note',text:'Tea with lemon',removed:false,map_source:true}]};
  /** @type {ChatMessage[]} */
  const jarvis = [first,second];
  const state = {jarvis_team:'anton-direct',jarvis,needs:[],feed:[],teams:[
    {id:'anton-direct',name:'Anton',jarvis:true,launched:true},
    {id:child,name:'Child',thread:true,launched:true},
    {id:'project',name:'Project',launched:true}]};
  const host = {stateStatus:200,teamStatus:200,teamNote:false};
  const unexpected = new Set();
  await page.route('**/*', route => {
    const {stateStatus,teamStatus,teamNote} = host;
    const url = new URL(route.request().url());
    assert.equal(url.origin,'https://anton.test');
    if (url.pathname === '/') return route.fulfill({contentType:'text/html; charset=utf-8',body:html});
    if (url.pathname === '/glod.js') return route.fulfill({contentType:'text/javascript',body:''});
    if (url.pathname === '/memory-graph.js') return route.fulfill({contentType:'text/javascript',body:read('crates/jarvis-app/mobile/memory-graph.js')});
    const font = new Map([['/f/text.ttf','Manrope-400.ttf'],['/f/display.ttf','Manrope-500.ttf'],
      ['/f/bold.ttf','Manrope-650.ttf'],['/f/serif.ttf','instrumentserif.ttf']]).get(url.pathname);
    if (font) return route.fulfill({contentType:'font/ttf',path:path.resolve(__dirname,'..','assets','fonts',font)});
    if (url.pathname === '/glod-poster.png') return route.fulfill({contentType:'image/png',path:path.resolve(__dirname,'..','assets','glod-poster.png')});
    if (url.pathname === '/api/state') return route.fulfill({status:stateStatus,json:stateStatus === 200 ? state : {}});
    if (url.pathname === '/api/read') return route.fulfill({json:{ok:true}});
    if (url.pathname === '/api/history') return route.fulfill({json:{team:'project',messages:[{...second,from:'lead',id:'reply1'}]}});
    if (url.pathname === '/api/team') {
      const id = url.searchParams.get('id');
      const members = id === child ? [{id:'anton',name:'Anton',lead:true}] : [];
      const messages = id === child ? [childMessage] : teamNote ? [{...first,to:'lead'}] :
        [...Array.from({length:61},(_,i) => ({...second,from:'lead',id:'reply'+i})),
        {...first,id:'internal',from:'worker',to:'lead'}];
      return route.fulfill({status:teamStatus,json:teamStatus === 200 ? {id,name:id,messages,members,perms:[]} : {}});
    }
    if (url.pathname.startsWith('/api/')) unexpected.add(url.pathname);
    return route.fulfill({status:404});
  });
  await page.goto('https://anton.test/');
  await page.locator('#search').waitFor();
  const toggle = page.locator('[data-a="memory-map"]'), map = page.locator('#memory-map');
  const points = map.locator('.map-point'), notes = map.locator('.map-note');
  return {state,host,toggle,map,points,notes,first,second,saved,childMessage,unexpected};
}

/** @param {import('playwright').Page} page @param {boolean} reduced */
async function check(page, reduced) {
  const {state,host,toggle,map,points,notes,first,second,saved,unexpected} = await fixture(page);
  await page.evaluate(() => openChat('jarvis'));
  assert.equal(await toggle.getAttribute('aria-label'),reduced ? 'Minneskarta' : 'Memory map');
  await toggle.press('Enter');
  assert.equal(await toggle.getAttribute('aria-expanded'),'true');
  assert.equal(await points.count(),2);
  assert.deepEqual(await notes.allTextContents(),['Tea <b>only</b>']);
  assert.doesNotMatch(await map.innerHTML(),/Forgotten|Old preference|File details|Reply body|<b>only/);
  assert.ok(await map.evaluate(el => el.scrollWidth <= el.clientWidth));
  assert.notEqual(await points.first().evaluate(el => getComputedStyle(el.parentElement,'::before').content),'none');
  await notes.first().press('Enter');
  assert.equal(await page.locator('#thread .msg:focus').getAttribute('data-id'),'one');
  assert.equal(await map.count(),0);
  await toggle.click();
  saved[0].removed = true;
  saved[0].map_source = false;
  state.jarvis.push({...second,id:'three'});
  const animated = await page.evaluate(async () => {
    await poll();
    return document.querySelector('#memory-map .map-point').parentElement.getAnimations().length;
  });
  assert.equal(animated > 0,!reduced);
  assert.equal(await points.count(),3);
  assert.equal(await notes.count(),0);
  assert.equal(await points.first().getAttribute('data-id'),'three');
  assert.equal(await map.getByRole('searchbox').count(),0);
  assert.equal(await map.locator('[data-a="map-only"]').count(),0);
  saved.push({id:'c',text:'Current',removed:false,map_source:true},{id:'d',text:'Also current',removed:false,map_source:true});
  const noteAnimated = await page.evaluate(async () => {
    await poll();
    return document.querySelector('#memory-map .map-note').getAnimations().length;
  });
  assert.equal(noteAnimated > 0,!reduced);
  assert.deepEqual(await notes.allTextContents(),['Current','Also current']);
  assert.equal(await map.locator('.map-row:has([data-id="one"]) .map-note').count(),2);
  saved.splice(2);
  await points.first().click();
  assert.equal(await page.locator('#thread .msg:focus').getAttribute('data-id'),'three');
  await toggle.click();
  saved[0].removed = false;
  saved[0].map_source = true;
  await page.evaluate(id => openChat(id),child);
  assert.equal(await map.count(),0);
  await toggle.click();
  assert.equal(await notes.count(),1);
  assert.deepEqual(await notes.allTextContents(),['Tea with lemon']);
  assert.equal(await points.first().getAttribute('data-id'),'child-one');
  host.teamStatus = 403;
  await page.evaluate(() => pollTeam());
  assert.equal(await map.count(),0);
  assert.equal(await toggle.count(),0);
  host.teamStatus = 200;
  await page.evaluate(() => poll());
  await page.evaluate(() => openChat('project'));
  await toggle.click();
  assert.equal(await points.count(),60);
  assert.equal(await notes.count(),0);
  const sender = await page.locator('#thread .msg[data-id="reply60"] small span').first().textContent();
  const name = sender.split(' · ')[0];
  assert.ok(name.length > 0 && (await points.first().textContent()).includes(name));
  assert.ok((await points.first().getAttribute('aria-label')).includes(name));
  assert.ok((await points.first().textContent()).includes(reduced?'Öppna meddelande':'Open message'));
  assert.equal(await map.getByRole('searchbox').count(),0);
  assert.equal(await map.locator('[data-id="reply0"],[data-id="internal"]').count(),0);
  await page.locator('[data-a="earlier"]').click();
  await page.locator('#thread.history').waitFor();
  assert.equal(await map.count(),0);
  assert.equal(await toggle.count(),0);
  await page.evaluate(() => openChat('jarvis'));
  state.jarvis.length = 0;
  await page.evaluate(() => poll());
  assert.equal(await toggle.count(),0);
  state.jarvis.push(first);
  await page.evaluate(() => poll());
  await toggle.click();
  state.jarvis.push(second);
  await page.evaluate(() => poll());
  await checkFilters(page,reduced,() => state.jarvis.push({...second,id:'newly-arrived'}));
  await page.evaluate(id => openChat(id),child);
  await toggle.click();
  assert.equal(await map.getByRole('searchbox').inputValue(),'');
  assert.equal(await map.locator('[data-a="map-only"]').getAttribute('aria-pressed'),'false');
  await map.getByRole('searchbox').fill('Tea');
  host.stateStatus = 401;
  await page.evaluate(() => poll());
  assert.equal(await map.count(),0);
  assert.equal(await toggle.count(),0);
  host.stateStatus = 200;
  await page.evaluate(async () => { await poll(); await pollTeam(); });
  await toggle.click();
  assert.equal(await map.getByRole('searchbox').inputValue(),'');
  assert.deepEqual([...unexpected],[]);
}

/** @param {import('playwright').Page} page */
async function checkEditedSource(page) {
  const {state,first,toggle,map,notes,points,unexpected} = await fixture(page);
  // Keep a second real note so a missing search field cannot mask a stale search result.
  const quote = 'Jasmine tea';
  const note = {id:'choice',text:quote,removed:false};
  const source = {...first,id:'edited',text:'I prefer Jasmine   tea',saved:[{...note,map_source:true}]};
  state.jarvis.splice(0,state.jarvis.length,first,source);
  await page.evaluate(async () => { await poll(); await openChat('jarvis'); });
  await toggle.click();
  const search = map.getByRole('searchbox');
  const stale = [];
  for (const [name,edit] of Object.entries({
    deleted:{text:'I prefer coffee'},
    quoted:{text:'I changed my mind.\n   > Jasmine tea'},
    attachment:{text:'I changed my mind.\n  Bifogad fil: uploads/anton-direct/1710000000000-Jasmine tea.txt'},
    sender:{from:'Anton',to:'user'},
    unconfirmed:{},
    missing:{},
  })) {
    state.jarvis[1] = source;
    await page.evaluate(() => poll());
    await search.fill(quote);
    assert.deepEqual(await notes.allTextContents(),[quote],name + ': positive control');
    state.jarvis[1] = {...source,...edit,saved:[name === 'missing' ? note : {...note,map_source:false}]};
    await page.evaluate(() => poll());
    assert.equal(await page.locator('#thread .msg[data-id="edited"]').count(),1,name);
    assert.equal(await search.inputValue(),quote,name);
    if (await notes.count() || await points.count() || !await map.locator('[role="status"]').count()) stale.push(name);
    await search.fill('');
    assert.equal(await points.count(),2,name + ': the message must remain visible');
    if (await map.locator('.map-note[data-id="edited"]').count()) stale.push(name + ': unfiltered');
  }
  assert.deepEqual(stale,[],'invalid private notes remained visible or searchable: ' + stale.join(', '));
  assert.deepEqual([...unexpected],[]);
}

/** @param {import('playwright').Page} page */
async function checkTeamSource(page) {
  const {host,toggle,map,points,notes,unexpected} = await fixture(page);
  // Even a positive flag cannot turn a project message to the lead into a private note.
  host.teamNote = true;
  await page.evaluate(() => openChat('project'));
  await toggle.click();
  assert.equal(await points.first().getAttribute('data-id'),'one');
  assert.equal(await notes.count(),0,'team user to lead displayed a private note');
  assert.equal(await map.getByRole('searchbox').count(),0);
  assert.equal(await map.locator('[data-a="map-only"]').count(),0);
  assert.deepEqual([...unexpected],[]);
}

/** @param {import('playwright').Page} page */
async function checkMapSelectionAfterInterruption(page) {
  const {state,host,toggle,map,first,second,childMessage,unexpected} = await fixture(page);
  state.jarvis = Array.from({length:38},(_,i) => ({...second,id:'reply'+i,at:i}));
  state.jarvis.push({...first,at:38},{...childMessage,id:'another',at:39});
  await page.evaluate(async () => { refreshing.add('state'); await poll(); await openChat('jarvis'); });
  await page.route('**/api/history?*',route => route.fulfill({status:503,json:{error:'History unavailable'}}));
  const lost = [];
  const only = map.locator('[data-a="map-only"]');
  const graph = map.locator('[data-a="map-graph"]');
  const search = map.getByRole('searchbox');
  const selected = map.locator('.graph-memory[data-id="one"][aria-pressed="true"]');
  for (const phase of ['dashboard','history']) {
    if (await map.count()) await toggle.click();
    await toggle.click();
    await only.click();
    await search.fill('tea');
    await graph.click();
    await map.locator('.graph-memory[data-id="one"]').tap();
    assert.equal(await selected.count(),1);
    if (phase === 'dashboard') {
      host.stateStatus = 503;
      await page.evaluate(() => poll());
      assert.equal(await map.count(),0);
      assert.equal(await toggle.count(),0);
      host.stateStatus = 200;
      state.jarvis.shift();
      state.jarvis.push({...second,id:'arrival',at:40});
      await page.evaluate(() => poll());
    } else {
      await page.locator('#thread [data-a="earlier"]').click();
      await page.locator('#toast').filter({hasText:'History unavailable'}).waitFor();
    }
    assert.equal(await page.locator('#thread .msg[data-id="one"]').count(),1);
    if (!await map.count() || !await selected.count() || await search.inputValue() !== 'tea'
        || await only.getAttribute('aria-pressed') !== 'true') lost.push(phase);
  }
  assert.deepEqual([...unexpected],[]);
  assert.deepEqual(lost,[],'the current map selection was lost during a temporary read failure');
}

/** @param {import('playwright').Page} page */
async function checkReconnectBeforeTeam(page) {
  const {state,host,childMessage,toggle,map,notes,unexpected} = await fixture(page);
  await page.evaluate(id => { refreshing.add('state'); refreshing.add(id); return openChat(id); },child);
  await toggle.click();
  await map.getByRole('searchbox').fill('lemon');
  assert.deepEqual(await notes.allTextContents(),['Tea with lemon']);
  const retry = page.locator('.pinned-needs [data-a="retry"]:enabled');
  const stale = [];
  /** @param {string} phase */
  async function checkFrozen(phase) {
    if (await map.count() || await toggle.count()) stale.push('map ' + phase);
    if (await retry.count()) stale.push('retry ' + phase);
  }
  // The earlier team read may arrive after the dashboard reports an entirely new interruption.
  const old = {...childMessage};
  const pattern = '**/api/team?*';
  const requested = page.waitForRequest(pattern);
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  await page.route(pattern,async route => {
    await gate;
    await route.fulfill({json:{id:child,name:'Child',members:[{id:'anton',name:'Anton',lead:true}],perms:[],messages:[old]}});
  },{times:1});
  const pending = page.evaluate(() => pollTeam());
  try {
    await requested;
    host.stateStatus = 503;
    await page.evaluate(() => poll());
    await checkFrozen('offline');
    host.stateStatus = 200;
    state.needs.push({kind:'fix',team:child,member:'anton',member_name:'Anton',at:10,interrupted:true});
    childMessage.id = 'fresh';
    childMessage.text = 'Fresh coffee';
    childMessage.saved = [{id:'new',text:'Fresh coffee',removed:false,map_source:true}];
    await page.evaluate(() => poll());
    assert.equal(await page.locator('.pinned-needs .need.fix').count(),1);
    await checkFrozen('after dashboard recovery');
  } finally { release(); await pending; }
  await checkFrozen('after the old team response');
  await page.evaluate(() => pollTeam());
  assert.equal(await retry.getAttribute('data-at'),'10');
  assert.equal(await page.locator('#thread .msg[data-id="fresh"]').count(),1);
  assert.equal(await map.count(),0,'a different source must not restore the old map');
  await toggle.click();
  assert.equal(await map.getByRole('searchbox').inputValue(),'');
  assert.deepEqual(await notes.allTextContents(),['Fresh coffee']);
  assert.deepEqual([...unexpected],[]);
  assert.deepEqual(stale,[],'stale actions returned before the current chat');
}

/** @param {import('playwright').Page} page */
async function checkRelistedChild(page) {
  const {state,childMessage,toggle,map,notes,unexpected} = await fixture(page);
  await page.evaluate(id => openChat(id),child);
  await toggle.click();
  assert.deepEqual(await notes.allTextContents(),['Tea with lemon']);
  await map.getByRole('searchbox').fill('lemon');
  // Drive the same two readers explicitly while the old team request is in flight.
  await page.evaluate(() => { refreshing.add('state'); refreshing.add(teamId); });
  const pattern = '**/api/team?*';
  const requested = page.waitForRequest(pattern);
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  await page.route(pattern,async route => {
    await gate;
    await route.fulfill({json:{id:child,name:'Child',members:[{name:'Anton',lead:true}],perms:[],
      messages:[{...childMessage,id:'delayed',text:'Old tea',saved:[{id:'old',text:'Old tea',removed:false,map_source:true}]}]}});
  },{times:1});
  const pending = page.evaluate(() => pollTeam());
  const stale = [];
  try {
    await requested;
    const [listed] = state.teams.splice(1,1);
    await page.evaluate(() => poll());
    if (await map.count() || await toggle.count()) stale.push('removed');
    state.teams.push(listed);
    await page.evaluate(() => poll());
    if (await map.count() || await toggle.count()) stale.push('relisted before fresh team read');
  } finally {
    release();
    await pending;
  }
  if (await map.count() || await toggle.count()) stale.push('late team response');
  childMessage.text = 'Fresh coffee';
  childMessage.saved = [{id:'new',text:'Fresh coffee',removed:false,map_source:true}];
  await page.evaluate(() => pollTeam());
  await toggle.click();
  assert.deepEqual(await notes.allTextContents(),['Fresh coffee']);
  assert.equal(await map.getByRole('searchbox').inputValue(),'');
  assert.deepEqual(stale,[],'stale map available: ' + stale.join(', '));
  assert.deepEqual([...unexpected],[]);
}

/** @param {import('playwright').Page} page @param {boolean} reduced */
async function checkGraph(page,reduced) {
  const {state,saved,second,map,toggle,unexpected}=await fixture(page);
  for (let i=3;i<=8;i++) state.jarvis.push({...second,id:'reply'+i});
  await page.evaluate(()=>poll());
  await page.evaluate(()=>openChat('jarvis'));
  assert.equal(await page.locator('#thread .msg[data-id]').count(),8);
  await toggle.click();
  const graph=map.locator('[data-a="map-graph"]');
  assert.equal(await graph.count(),1,'the phone needs a graph in the open chat');
  await graph.click();
  assert.equal(await graph.getAttribute('aria-pressed'),'true');
  const messages=map.locator('.graph-message'), leaves=map.locator('.graph-memory');
  assert.equal(await messages.count(),6);
  assert.equal(await leaves.count(),0);
  assert.equal(await map.locator('[data-a="map-newer"]').isDisabled(),true);
  await map.locator('[data-a="map-older"]').click();
  assert.equal(await messages.count(),2);
  assert.equal(await leaves.count(),1);
  assert.equal(await leaves.first().getAttribute('data-id'),'one');
  await leaves.first().tap();
  assert.equal(await map.locator('.map-note').textContent(),'Tea <b>only</b>');
  assert.doesNotMatch(await map.innerHTML(),/Forgotten|Old preference|File details|Reply body|<b>only/);
  saved.push({id:'c',text:'Current',removed:false,map_source:true});
  await page.evaluate(()=>poll());
  assert.equal(await leaves.first().textContent(),'2');
  assert.equal(await map.locator('.map-note').count(),2);
  saved[0].map_source=false;
  await page.evaluate(()=>poll());
  assert.equal(await leaves.first().textContent(),'1');
  assert.equal(await map.locator('.map-note').textContent(),'Current');
  const query=map.getByRole('searchbox');
  await query.fill('other');
  assert.equal(await messages.count(),0);
  await query.fill('curr');
  assert.equal(await messages.count(),1);
  await query.fill('');
  await page.setViewportSize({width:320,height:680});
  await map.locator('.graph-memory').first().press('Enter');
  const bounds=await map.locator('.graph-memory,.graph-message').evaluateAll(nodes=>nodes.map(node=>node.getBoundingClientRect().toJSON()));
  assert.ok(bounds.every(r=>r.width>=44 && r.height>=44 && r.left>=0 && r.right<=320));
  assert.ok(await map.evaluate(el=>el.scrollWidth<=el.clientWidth));
  await map.locator('.map-note').first().tap();
  assert.equal(await page.locator('#thread .msg:focus').getAttribute('data-id'),'one');
  await page.evaluate(()=>openChat('project'));
  await toggle.click();
  await graph.click();
  assert.equal(await messages.count(),6);
  assert.equal(await leaves.count(),0);
  assert.equal(await map.locator('[data-id="internal"]').count(),0);
  assert.equal(await graph.getAttribute('aria-label'),reduced?'Graf':'Graph');
  await messages.nth(1).tap();
  await map.locator('.map-point').tap();
  assert.equal(await page.locator('#thread .msg:focus').getAttribute('data-id'),'reply59');
  assert.deepEqual([...unexpected],[]);
}

/** @param {import('playwright').Page} page @param {boolean} reduced */
async function checkGraphArrival(page,reduced) {
  const {state,map,toggle,unexpected}=await fixture(page);
  const details=['Tyst vagn nära fönstret','Hotell nära hamnen','Kvällspromenad vid kajen',
    'Lördag i skärgården','Lunch vid bryggan','Kamera och extra batteri'];
  const start=Date.now()-600000;
  state.jarvis=details.map((text,i)=>({id:'m'+i,from:'user',to:'Anton',text,at:start+i*60000,
    saved:i%2?[]:[{id:'p'+i,removed:false,map_source:true,text}]}));
  await page.setViewportSize({width:390,height:844});
  await page.evaluate(()=>poll());
  await page.evaluate(()=>openChat('jarvis'));
  await toggle.click();
  await map.locator('[data-a="map-graph"]').tap();
  assert.equal(await map.locator('.graph-memory').count(),3);
  const newest=state.jarvis[5];
  if (!newest.saved) throw Error('Missing fixture');
  newest.saved.push({id:'p5',text:newest.text,removed:false,map_source:true});
  const active=await page.evaluate(async ()=>{
    await poll();
    return Array.from(document.querySelectorAll('.graph-memory')).filter(b=>b.getAnimations().length).map(b=>b.getAttribute('data-id'));
  });
  assert.equal(await map.locator('.graph-memory').count(),4);
  if(process.env.ANTON_MAP_SHOTS){
    const engine=page.context().browser()?.browserType().name();
    const name='mobile-'+engine+(reduced?'-sv':'-en')+'.png';
    await page.evaluate(()=>document.fonts.ready.then(()=>true));
    await page.screenshot({path:path.join(process.env.ANTON_MAP_SHOTS,name),animations:'disabled'});
  }
  assert.deepEqual(active,reduced?[]:['m5'],'only the arriving memory should animate');
  assert.ok(await map.evaluate(el=>el.scrollWidth<=el.clientWidth));
  newest.saved[0].removed=true;
  await page.evaluate(()=>poll());
  assert.equal(await map.locator('.graph-memory[data-id="m5"]').count(),0);
  assert.deepEqual([...unexpected],[]);
}

/** @param {import('playwright').Page} page */
async function checkShortPhoneSelection(page) {
  await page.setViewportSize({width:320,height:568});
  const {state,first,second,map,toggle,unexpected}=await fixture(page);
  // Four messages put the saved source at the upper right, in easy reach.
  state.jarvis=[{...second,id:'older',at:1},second,{...first,at:3},{...second,id:'latest',at:4}];
  await page.evaluate(async ()=>{ await poll(); await openChat('jarvis'); });
  await toggle.tap();
  await map.locator('[data-a="map-graph"]').tap();
  assert.equal(await map.locator('.map-note').count(),0);
  await map.locator('.graph-memory[data-id="one"]').tap();
  assert.equal(await map.locator('.map-note').textContent(),first.saved[0].text);
  // Tapping the detail would make Playwright scroll it into view, hiding a clipped result.
  await page.waitForFunction(()=>document.querySelector('.map-note')?.getAnimations().length===0);
  const visibleHeight=await map.evaluate(panel=>{
    const note=panel.querySelector('.map-note')?.getBoundingClientRect();
    if (!note) throw Error('Selected note disappeared');
    const bounds=panel.getBoundingClientRect();
    return Math.max(0,Math.min(note.bottom,bounds.bottom,innerHeight)-Math.max(note.top,bounds.top,0));
  });
  assert.ok(Math.round(visibleHeight)>=44,`Only ${visibleHeight}px of the selected memory are visible after tapping its node`);
  console.log('Selected memory visible after tap at 320x568:',visibleHeight,'px');
  await map.locator('.map-note').tap();
  assert.equal(await page.locator('#thread .msg:focus').getAttribute('data-id'),'one');
  assert.deepEqual([...unexpected],[]);
}

/** @param {import('playwright').Page} page */
async function checkDiscord(page) {
  const {state,first,map,toggle,points,notes,unexpected}=await fixture(page);
  state.jarvis.push({...first,id:'discord-in',from:'discord',at:3,text:'> A community suggestion'});
  await page.evaluate(()=>poll());
  await page.evaluate(()=>openChat('jarvis'));
  const external=page.locator('#thread .msg[data-id="discord-in"]');
  assert.match(await external.locator('small span').first().innerText(),/^Discord ·/);
  assert.equal(await external.evaluate(el=>el.classList.contains('me')),false);
  await toggle.click();
  assert.match(await points.first().innerText(),/Discord/);
  assert.equal(await notes.count(),1,'an external sender cannot supply an owner memory');
  await map.locator('[data-a="map-graph"]').click();
  assert.equal(await map.locator('.memory-orbit bdi').textContent(),'Discord');
  assert.equal(await map.locator('.graph-memory[data-id="discord-in"]').count(),0);
  await points.first().tap();
  assert.equal(await page.locator('#thread .msg:focus').getAttribute('data-id'),'discord-in');
  assert.deepEqual([...unexpected],[]);
}

async function main() {
  const failures = [];
  for (const engine of [chromium,webkit]) {
    let browser;
    try {
      browser = await engine.launch(engine === chromium ? {channel:'chrome',chromiumSandbox:true} : {});
    } catch (error) {
      console.error(engine.name(),'launch failed, no cases run',error);
      failures.push(engine.name()+' launch');
      continue;
    }
    try {
      for (const run of [checkReconnectBeforeTeam,checkMapSelectionAfterInterruption,check,checkEditedSource,checkTeamSource,checkRelistedChild,checkGraph,checkGraphArrival,checkShortPhoneSelection,checkDiscord]) {
        for (const reduced of [true,false]) {
          const label = [engine.name(),run.name,reduced?'sv dark reduced':'en light'].join(' ');
          const page = await browser.newPage({locale:reduced?'sv':'en',viewport:{width:360,height:800},
            isMobile:true,hasTouch:true,colorScheme:reduced?'dark':'light',reducedMotion:reduced?'reduce':'no-preference'});
          page.setDefaultTimeout(5000);
          try {
            await run(page,reduced);
            console.log('PASS',label);
          } catch (error) {
            failures.push(label);
            console.error('FAIL',label,error);
          } finally { await page.close(); }
        }
      }
    } finally { await browser.close(); }
  }
  assert.deepEqual(failures,[]);
}
main().catch(error => { console.error(error); process.exitCode = 1; });
