// Every screen of the phone page as a picture, for reviewing how it looks. Synthetic host, no accounts.
// Run with Playwright available on NODE_PATH: node scripts/phone-gallery.cjs <folder> [words in the names]
'use strict';
const {readFileSync, mkdirSync, existsSync} = require('node:fs');
const path = require('node:path');
const {chromium} = require('playwright');

const root = path.resolve(__dirname, '..');
const read = file => readFileSync(path.join(root, file), 'utf8');
// New words wait outside the catalog until they are merged. PHONE_WORDS names a file with them.
const catalog = JSON.parse(read('locales/translations.json')), extra = process.env.PHONE_WORDS;
if (extra && existsSync(extra)) Object.assign(catalog.messages, JSON.parse(readFileSync(extra, 'utf8')));
const html = read('crates/jarvis-app/mobile/index.html').replace('{{WORDS}}', () => JSON.stringify(catalog).replaceAll('<', '\\u003c'));
const assets = {
  '/glod.js':'crates/jarvis-app/mobile/glod.js', '/scenes.js':'crates/jarvis-app/mobile/scenes.js', '/glod-mask.png':'assets/glod-mask.png', '/glod-poster.png':'assets/glod-poster.png',
  '/f/text.ttf':'assets/fonts/Manrope-400.ttf', '/f/display.ttf':'assets/fonts/Manrope-500.ttf',
  '/f/bold.ttf':'assets/fonts/Manrope-650.ttf', '/f/serif.ttf':'assets/fonts/instrumentserif.ttf',
};
const [folder, ...only] = process.argv.slice(2);
if (!folder) throw new Error('Which folder?');
mkdirSync(folder, {recursive:true});

const FIX = 'anton-direct-1a2b3c', BUILD = 'anton-direct-9f8e7d', ROME = 'anton-direct-0d0d0d', NET = 'anton-direct-7c7c7c', TRAIN = 'anton-direct-5b5b5b';
const now = Date.now(), min = 60_000;
const strip = text => text.replace(/\[([^\]]+)\]\(#anton[^)]*\)/g, '$1');
const anton = (id, text, ago) => ({id, from:'Anton', to:'user', text:strip(text), ...(strip(text) !== text ? {linked:text} : {}), at:now - ago * min});
const me = (id, text, ago) => ({id, from:'user', to:'Anton', text, at:now - ago * min});
const LONG = '## Så hänger det ihop\n\nBygget väntar på **två saker** varje gång:\n\n1. Shaders kompileras om, också när inget har ändrats.\n2. Testerna startar en ny databas per fil.\n\n### Vad jag har mätt\n\n| Steg | Före | Efter |\n|---|---:|---:|\n| Shaders | 40 s | 3 s |\n| Tester | 95 s | 61 s |\n| Totalt | 2 min 40 s | 1 min 28 s |\n\nSå här ser ändringen ut:\n\n```rust\nlet key = hash(&source, &defines);\nif let Some(found) = cache.get(&key) {\n    return Ok(found.clone());\n}\n```\n\n- Inget annat i `build.rs` är rört.\n- Läs mer i [dokumentationen](https://example.com/cache).\n\nJag har inte provat på en dator utan grafikkort.';
const perm = (id, member, tool, full) => ({id, team:'demoatlas', member, tool, detail:full, full, at:now - 2 * min});
// Everything an answer can hold at once, with wide code, a wide table and things that must stay text.
const MARKS = 'Kort svar: *ja*, med ett `undantag`.\n\n> Du skrev att det var bråttom.\n\n- Först\n  - Under det första\n  - Och ett till\n- Sedan\n\n1. Ett\n2. Två\n\n---\n\n| Fil | Vad som ändrats | Rader | Varför |\n|:--|:--|--:|:--|\n| `src/render/frame.rs` | Väntar en gång per bild | 14 | Bilden kom för sent |\n| `src/net/rollback.rs` | Sparar tolv steg | 132 | Åtta räckte inte |\n\n```\ncargo test -p net --release -- --nocapture --test-threads 1 rollback_keeps_the_last_twelve_steps\n```\n\n![bild](https://example.com/bild.png) <b>inte fet</b> [inte länk](javascript:alert(1)) https://example.com/a_(b).';
// What is being done, with the steps behind it.
const step = (kind, key, object, ago, failed = false) => ({kind, key, object, at:now - ago * min, failed});
const at = (member, steps) => ({...steps.at(-1), member, waiting:false, started_at:now - 4 * min, updated_at:now, steps:steps.length, steps_more:false, recent:steps});
const BUILDS = at('Anton', [step('search','Searching the files',null,4), step('read','Reading {object}','build.rs',3.5), step('read','Reading {object}','Cargo.toml',3.2), step('edit','Editing {object}','build.rs',3), step('test','Running tests',null,2,true), step('edit','Editing {object}','a-very-long-name-of-a-file-in-the-project.config.production.json',1)]);
const TEAM = at('engine', [step('edit','Editing {object}','frame.rs',1)]);
const question = {id:'q1', question:'Vill du att jag bokar tåget 08:12 till Rom?', recommended:true, at:now - 9 * min,
  options:[{label:'Boka 08:12', detail:'1 240 kr, framme 14:05. Går att avboka till i morgon.'}, {label:'Vänta', detail:'Jag frågar igen i kväll.'}, {label:'Visa andra tider', detail:''}]};
const members = [['lead','working','Skickar meddelande → engine','send'],['engine','working','Redigerar src/render/frame.rs','edit'],['netcode','waiting','Väntar på ditt OK','wait'],['tester','error','Fel','fault'],['reviewer','idle','Redo','rest']]
  .map(([name, status, activity, scene], i) => ({id:'m' + i, name, lead:!i, status, activity, scene, at:now, error:status === 'error' ? 'Modellen är överbelastad just nu. Försök igen om en stund.' : null, model:'Claude Opus 5.5'}));

function day() {
  const team = (id, name, more) => ({id, name, launched:true, status:'idle', headline:'Redo', working:0, members:1, unread:0, perms:0, thread:true, project:null, last:null, ...more});
  const last = (from, text, ago) => ({from, text, at:now - ago * min});
  return {
    supports_read_through:true, page:'', first_name:'Alex', jarvis_team:'anton-direct', archived:[], feed:[], now,
    projects:[{path:'R:/demoatlas', name:'demoatlas'}], resources:{mode:'balanced', paused_heavy:false, cpu_temp_label:'62 °C'},
    needs:[
      {kind:'approve', team_name:'demoatlas', perm:perm('p1','netcode','terminalen','cargo bench -p net -- --save-baseline before\n\nMät nätkoden före ändringen'), at:now},
      {kind:'fix', team:'demoatlas', team_name:'demoatlas', member:'m3', member_name:'tester', detail:'Modellen är överbelastad just nu. Försök igen om en stund.', at:now - 6 * min},
      {kind:'reply', team:FIX, team_name:'Fixa exportknappen', from:'Anton', detail:'Knappen fungerar i Safari igen.', count:1, at:now - 6 * min}],
    jarvis:[me('j1','Kan du kolla varför bygget av demoatlas tar så lång tid?',95), anton('j2','Det är shader-kompileringen som tar 40 sekunder. Jag har bett engine-agenten cacha den mellan byggen. Jag säger till när det är klart.',94),
      me('j3','Exportknappen gör inget i Safari, bygget är segt och jag behöver en plan för Rom.',40),
      anton('j4',`Jag har startat tre trådar: [Fixa exportknappen](#${FIX}), [Snabba upp bygget](#${BUILD}) och [Resan till Rom](#${ROME}). Du behöver inte göra något nu.`,38),
      anton('j5',`[Fixa exportknappen](#${FIX}) är klar. Knappen fungerar i Safari igen, provat i tre versioner.`,5)],
    teams:[
      team('anton-direct','Anton',{jarvis:true, thread:false}),
      team(FIX,'Fixa exportknappen',{unread:1, last:last('Anton','Knappen fungerar i Safari igen.',6)}),
      team(BUILD,'Snabba upp bygget',{status:'working', working:1, lead_busy:true, live:BUILDS, phase:'Arbetar', activity:'Kör tester', last:last('user','Kan du även mäta testerna?',12)}),
      team(ROME,'Resan till Rom',{status:'waiting', perms:1, last:last('Anton','Får jag läsa tågtiderna på webben?',9)}),
      team(NET,'Nätkod och ping mellan Europa och USA',{project:'demoatlas', last:last('user','Tack. Gör samma sak för testerna.',3)}),
      team('demoatlas','demoatlas',{thread:false, status:'working', working:2, members:5, perms:1, live:TEAM, activity:'Redigerar src/render/frame.rs', last:last('lead','Status: två uppgifter pågår, en i granskning. Tester kraschade på en modellöverbelastning.',4)}),
      team('island-demo','island-demo',{thread:false, launched:false, status:'offline', members:2})],
  };
}
const quiet = () => { const s = day(); s.needs = []; s.teams.forEach(t => { t.perms = 0; t.unread = 0; t.lead_busy = false; t.live = null; t.working = 0; t.status = t.launched ? 'idle' : 'offline'; }); return s; };
const first = () => { const s = day(); return {...s, needs:[], jarvis:[], teams:[s.teams[0]], projects:[], first_name:null}; };
const details = {
  [FIX]:{messages:[{id:'brief', from:'@anton', to:'lead', text:'Mål: exportknappen ska fungera i Safari igen. Läs först koden och visa hur du har provat.', at:now - 39 * min}, anton('f1','Knappen fungerar i Safari igen. Svar till [Huvudchatt](#anton-direct).',6)], members:[], perms:[]},
  [NET]:{messages:[me('n1','Varför tappar spelare anslutningen?',22), anton('n2',LONG,18), anton('n4',MARKS,17), me('n3','Tack. Gör samma sak för testerna.',3)], members:[], perms:[]},
  [BUILD]:{messages:[me('b1','Kan du även mäta testerna?',12)], members:[], perms:[]},
  [ROME]:{messages:[anton('r1','Får jag läsa tågtiderna på webben?',9)], members:[], perms:[perm('p2','Anton','webben','https://example.com/rom')]},
  demoatlas:{messages:[me('a1','Gör klart frame pacing och rollback idag. Fråga mig innan ni rör build-scripten.',30), {id:'a2', from:'lead', to:'user', text:'Status: två uppgifter pågår, en i granskning. Tester kraschade på en modellöverbelastning.', at:now - 4 * min}],
    members, perms:[perm('p1','netcode','terminalen','cargo bench -p net')], logs:[{member:'engine', kind:'tool', text:'Läser src/render/frame.rs', at:now - 2 * min},{member:'engine', kind:'text', text:'Hittade en dubbel väntan på vsync i present().', at:now - min}],
    tasks:[{n:1,title:'Frame pacing at 144 Hz',status:'inprogress',who:'engine'},{n:5,title:'Review input buffering PR',status:'review',who:'reviewer'},{n:3,title:'Snapshot tests for HUD',status:'todo',who:'tester'},{n:6,title:'Split world streaming',status:'done',who:'lead'}],
    goal:{total:7,done:2,planned:2,working:2,review:1,percent:29}, roadmap:{title:'',total:0,done:0,milestones:[]}},
  'island-demo':{messages:[], members:[], perms:[], launched:false},
};

async function open(browser, {language, theme, width, height}, state) {
  const page = await browser.newPage({locale:language, viewport:{width, height}, deviceScaleFactor:2, isMobile:true, hasTouch:true, reducedMotion:'reduce', colorScheme:theme});
  page.setDefaultTimeout(8000);
  page.on('pageerror', e => console.error(language, theme, e.message));
  const host = {state, offline:false};
  await page.route('**/*', route => {
    const url = new URL(route.request().url()), json = body => route.fulfill({json:body});
    if (host.offline && url.pathname.startsWith('/api')) return route.abort();
    if (url.pathname === '/') return route.fulfill({contentType:'text/html; charset=utf-8', body:html});
    if (assets[url.pathname]) return route.fulfill({path:path.join(root, assets[url.pathname])});
    if (url.pathname === '/api/state') return json(host.state);
    if (url.pathname === '/api/read') return json({ok:true});
    if (url.pathname === '/api/search') return json({hits:url.searchParams.get('q').startsWith('x') ? [] : [{id:'f1', team:FIX, team_name:'Fixa exportknappen', from:'Anton', text:'Knappen fungerar i Safari igen.', at:now - 6 * min}, {id:'j3', team:'jarvis', team_name:'Anton', from:'Du', text:'Exportknappen gör inget i Safari, bygget är segt och jag behöver en plan för Rom.', at:now - 40 * min}]});
    if (url.pathname === '/api/team') { const id = url.searchParams.get('id'), t = host.state.teams.find(t => t.id === id); return json({...t, logs:[], tasks:[], ...details[id]}); }
    return route.fulfill({status:404});
  });
  await page.goto('https://anton.test/');
  // The phone's own text size, such as PHONE_TEXT=28 for large text.
  if (process.env.PHONE_TEXT) await page.addStyleTag({content:`html{font-size:${Number(process.env.PHONE_TEXT)}px!important}`});
  await page.locator('#search').waitFor();
  await page.waitForTimeout(400);
  return {page, host};
}

// Each part is one page of its own, so the parts run at the same time.
const parts = {
  async states({visit, shot}) {
    await shot((await visit(first())).page, 'm01-forsta-dagen');
    await shot((await visit(quiet())).page, 'm02-lugnt');
  },
  async question({visit, shot, chat, back}) {
    const state = day();
    state.needs = state.needs.slice(2);
    state.teams.find(t => t.id === 'demoatlas').perms = 0;
    Object.assign(state.teams.find(t => t.id === ROME), {perms:0, status:'idle', asks:[question]});
    details[TRAIN] = {messages:[me('t1','Kan du boka tåget?',12), {id:'q1', from:'Anton', to:'user', text:question.question + '\n\n1. Boka 08:12\n2. Vänta\n3. Visa andra tider', at:question.at}], members:[], perms:[]};
    state.teams.push({...state.teams.find(t => t.id === ROME), id:TRAIN, name:'Tåget till Rom', asks:[{...question, options:question.options}]});
    state.teams.find(t => t.id === ROME).asks = [];
    const {page} = await visit(state);
    await shot(page, 'm20-fraga-start');
    await chat(page, TRAIN, 'm21-fraga-i-trad', '.msg .opt');
  },
  async menus({visit, shot, chat, back}) {
    const {page} = await visit(day());
    await chat(page, NET, 'm08-trad-langt-svar', '.msg[data-id="n2"]');
    await page.locator('.msg[data-id="n4"]').evaluate(m => m.scrollIntoView());
    await shot(page, 'm22-markdown');
    await page.click('[data-a="sheet"]');
    await shot(page, 'm23-meny');
    await page.keyboard.press('Escape');
    await back(page);
    await chat(page, 'demoatlas', 'm12-projekt', '.msg[data-id="a2"]');
    await page.click('[data-a="sheet"][data-kind="stop"]');
    await shot(page, 'm24-stoppa');
  },
  async start({visit, shot}) {
    const {page} = await visit(day());
    await shot(page, 'm03-start');
    await shot(page, 'm04-start-hela', true);
    await page.click('.start');
    await page.locator('.msg').first().waitFor();
    await shot(page, 'm05-huvudchatt');
    await page.fill('textarea', 'Kan du titta på varför sidan laddar långsamt på telefonen?\nDet började i går, efter att vi bytte bilder.');
    await shot(page, 'm06-skriver');
  },
  async threads({visit, shot, chat, back}) {
    const {page} = await visit(day());
    await chat(page, FIX, 'm07-trad-klar', '.msg[data-id="f1"]');
    await back(page);
    await chat(page, NET, 'm08-trad-langt-svar', '.msg[data-id="n2"]');
    await page.locator('#thread').evaluate(t => { t.scrollTop = 0; });
    await shot(page, 'm09-trad-langt-svar-topp');
    await back(page);
    await chat(page, BUILD, 'm10-trad-arbetar', '.work');
    await back(page);
    await chat(page, ROME, 'm11-trad-vantar', '.need');
  },
  async project({visit, shot, chat}) {
    const {page} = await visit(day());
    await chat(page, 'demoatlas', 'm12-projekt', '.msg[data-id="a2"]');
    await page.click('[data-a="sheet"][data-kind="more"]');
    await page.click('#sheet [data-a="graph"]');
    await page.locator('.aglist').first().waitFor();
    await shot(page, 'm13-karta');
    await page.locator('.agrow').nth(1).click();
    await shot(page, 'm14-agent');
  },
  // What the owner stopped waits in its own chat, and what Anton saved stands under the message.
  async stopped({visit, shot, chat}) {
    const state = day();
    state.needs = [{kind:'paused', team:NET, team_name:'Nätkod och ping mellan Europa och USA', member:'m9', member_name:'Anton', detail:'Stoppad av dig', at:now - min}];
    state.teams.forEach(t => { t.perms = 0; if (t.status === 'waiting') t.status = 'idle'; });
    details[NET] = {...details[NET], messages:details[NET].messages.map(m => m.id === 'n3' ? {...m, text:'Tack. Gör samma sak för testerna. Jag är förresten ledig på fredagar.',
      saved:[{id:'s1', text:'Jag är ledig på fredagar.', replaced:null, removed:false}, {id:'s2', text:'Svara kort.', replaced:'Svara utförligt.', removed:false}]} : m)};
    const {page} = await visit(state);
    await shot(page, 'm25-pausad-start');
    await chat(page, NET, 'm26-pausad-i-chatten', '.need');
  },
  async goals({visit, shot, chat}) {
    const {page} = await visit(day());
    await chat(page, 'demoatlas', 'm12-projekt', '.msg[data-id="a2"]');
    // With large text the goals are in the menu.
    const goals = page.locator('.chathead [data-a="goal"]');
    if (!await goals.isVisible()) await page.click('[data-kind="more"]');
    await page.locator('[data-a="goal"]:visible').click();
    await shot(page, 'm15-mal');
  },
  async search({visit, shot, chat, back}) {
    const {page} = await visit(day());
    await chat(page, 'island-demo', 'm16-projekt-avstangt', '.notice');
    await back(page);
    await page.fill('#search', 'safari');
    await page.locator('[data-anchor="f1"]').waitFor();
    await shot(page, 'm17-sok');
    await page.fill('#search', 'xyz');
    await page.waitForTimeout(500);
    await shot(page, 'm18-sok-utan-traff');
  },
  async offline({visit, shot}) {
    const {page, host} = await visit(day());
    host.offline = true;
    await page.waitForFunction(() => document.querySelector('#dot').className.includes('bad'));
    await shot(page, 'm19-frankopplad');
  },
};

async function draw(browser, kind, part) {
  const tag = `${kind.language}-${kind.theme}-${kind.width}`, pages = [];
  const visit = async state => { const made = await open(browser, kind, state); pages.push(made.page); return made; };
  const shot = async (page, name, fullPage = false) => {
    if (only.length && !only.some(word => `${name}-${tag}`.includes(word))) return;
    await page.waitForTimeout(150);
    await page.screenshot({path:path.join(folder, `${name}-${tag}.png`), fullPage});
  };
  const back = async page => { await page.click('[data-a="back"]'); await page.locator('#search').waitFor(); };
  const chat = async (page, id, name, ready) => {
    await page.click(`.chat-row[data-team="${id}"]`);
    await page.locator(ready).first().waitFor();
    await shot(page, name);
  };
  try { await parts[part]({visit, shot, chat, back}); } finally { await Promise.all(pages.map(page => page.close())); }
}

(async () => {
  const phone = {width:390, height:844}, small = {width:320, height:568}, tablet = {width:820, height:1180};
  const kinds = [['sv','light',phone],['sv','dark',phone],['sv','light',small],['de','light',phone],['ar','dark',phone],['en','light',tablet],['ja','light',phone]]
    .map(([language, theme, size]) => ({language, theme, ...size}));
  const jobs = kinds.flatMap(kind => Object.keys(parts).map(part => ({kind, part})));
  const browser = await chromium.launch({channel:'chrome', chromiumSandbox:true});
  await Promise.all(Array.from({length:8}, async () => {
    for (let job; (job = jobs.shift());) {
      try { await draw(browser, job.kind, job.part); }
      catch (error) { console.error(job.part, job.kind, error.message.split('\n').slice(0, 4).join('\n')); process.exitCode = 1; }
    }
  }));
  await browser.close();
})();
