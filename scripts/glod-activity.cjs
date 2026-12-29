// Offline companion regression. Run with Playwright available on NODE_PATH.
// Exercise the real page, dashboard polling, header and voice overrides.
'use strict';
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const path = require('node:path');
const {chromium, webkit} = require('playwright');
const read = file => readFileSync(path.resolve(__dirname, '..', file), 'utf8');
const html = read('crates/jarvis-app/mobile/index.html').replace('{{WORDS}}', () => read('locales/translations.json'));

const idle = {status:'idle'};
const working = {status:'working', phase:'Arbetar'};
const waiting = {status:'waiting', perms:1, phase:'Tänker'};
const error = {status:'error'};
const cases = [
  ['worker writing', idle, working, 'Arbetar', 'Redo'],
  ['worker waiting', idle, waiting, 'Väntar på dig', 'Redo'],
  ['worker failed', idle, error, 'Fel', 'Redo'],
  ['stopping worker', idle, {...waiting, launched:false}, 'Redo', 'Redo'],
  ['stopped worker error', idle, {...error, launched:false}, 'Redo', 'Redo'],
  ['stale quick reply', idle, {...working, launched:false, phase:'Tänker'}, 'Redo', 'Redo'],
  ['personal task', {status:'working', phase:'Analyserar'}, waiting, 'Analyserar', 'Analyserar'],
  ['personal approval', waiting, working, 'Väntar på dig', 'Väntar på dig'],
  ['personal failure', error, working, 'Fel', 'Fel'],
  ['stopped assistant', {...working, launched:false}, working, 'Arbetar', 'Redo'],
  ['all idle', idle, idle, 'Redo', 'Redo'],
];

function dashboard(direct, worker) {
  const teams = [
    {id:'project', name:'Project', jarvis:false, launched:true, ...worker},
    {id:'home', name:'Anton', jarvis:true, launched:true, ...direct},
  ];
  const needs = teams.flatMap(t => t.perms
    ? [{kind:'approve', team_name:t.name, perm:{team:t.id, id:'req', member:'Lead', tool:'Edit'}}]
    : t.status === 'error' ? [{kind:'fix', team:t.id, team_name:t.name, member_name:'Lead'}] : []);
  return {jarvis_team:'home', jarvis:[], feed:[], teams, needs};
}

async function check(engine) {
  const browser = await engine.launch(engine === chromium ? {channel:'chrome', chromiumSandbox:true} : {});
  const failures = [];
  try {
    const page = await browser.newPage({locale:'en', viewport:{width:390,height:844}, isMobile:true,
      hasTouch:true, reducedMotion:'reduce'});
    page.setDefaultTimeout(5000);
    page.on('pageerror', e => failures.push(e.message));
    let state = dashboard(idle, idle);
    await page.route('**/*', route => {
      const url = new URL(route.request().url());
      assert.equal(url.origin, 'https://anton.test');
      if (url.pathname === '/') return route.fulfill({contentType:'text/html; charset=utf-8', body:html});
      if (url.pathname === '/glod.js') return route.fulfill({contentType:'text/javascript',body:''});
      if (url.pathname === '/api/state') return route.fulfill({json:state});
      return route.fulfill({status:404});
    });
    await page.goto('https://anton.test/');
    await page.locator('#search').waitFor();
    for (const mini of [false, true]) {
      if (mini) await page.locator('.start[data-team="jarvis"]').click();
      for (const [name, direct, worker, landing, personal] of cases) {
        state = dashboard(direct, worker);
        const actual = await page.evaluate(async () => {
          await poll();
          const label = document.querySelector('.chathead .s')?.textContent;
          return {phase:orb.dataset.phase, label, hidden:orb.hidden, online:$('#dot').className === 'dot ok',
            expectedLabel:word(orb.dataset.phase === 'Redo' ? 'Your personal assistant' : phaseNames[orb.dataset.phase])};
        });
        const expected = mini ? personal : landing;
        if (actual.phase !== expected || actual.hidden || !actual.online || (mini && actual.label !== actual.expectedLabel)) {
          failures.push({mini,name,expected,actual});
        }
      }
      const voice = await page.evaluate(() => {
        updateGlod('Talar');
        const result = orb.dataset.phase;
        updateGlod();
        return [result,orb.dataset.phase];
      });
      assert.deepEqual(voice,['Talar','Redo']);
    }
    console.log(engine.name(), cases.length * 2, 'screen states, failures', failures.length);
    for (const failure of failures) console.log(engine.name(), failure.mini ? 'direct' : 'landing',
      failure.name, failure.expected, failure.actual?.phase || failure);
    return failures.length;
  } finally { await browser.close(); }
}

(async () => {
  let failed = 0;
  for (const engine of [chromium, webkit]) failed += await check(engine);
  assert.equal(failed,0,'Glöd activity mismatches');
})().catch(error => { console.error(error); process.exitCode = 1; });
