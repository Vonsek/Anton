// Real phone page, isolated host responses, no saved profile or accounts.
// Run with Playwright available on NODE_PATH: node scripts/phone-goals.cjs
'use strict';
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const path = require('node:path');
const {chromium, webkit} = require('playwright');

const root = path.resolve(__dirname, '..');
const read = file => readFileSync(path.join(root, file), 'utf8');
const html = read('crates/jarvis-app/mobile/index.html').replace('{{WORDS}}', () => read('locales/translations.json'));
const assets = {
  '/glod.js':'crates/jarvis-app/mobile/glod.js', '/scenes.js':'crates/jarvis-app/mobile/scenes.js',
  '/glod-mask.png':'assets/glod-mask.png', '/glod-poster.png':'assets/glod-poster.png',
  '/f/text.ttf':'assets/fonts/Manrope-400.ttf', '/f/display.ttf':'assets/fonts/Manrope-500.ttf',
  '/f/bold.ttf':'assets/fonts/Manrope-650.ttf', '/f/serif.ttf':'assets/fonts/instrumentserif.ttf'
};

function project() {
  const task = (team, number, title, status, owner, tested = false, running = false) => ({
    id:team + '-' + number, team, number, title, status, owner,
    tested_revision:tested ? 'a'.repeat(40) : null, running,
  });
  return {
    id:'orbit', name:'Orbit', launched:true, status:'working', headline:'Working',
    perms:[], messages:[], members:[], logs:[], roadmap_error:false,
    tasks:[
      {n:3,title:'Compile',status:'inprogress',who:'Helper'},
      {n:4,title:'Check',status:'review',who:'Reviewer'},
    ],
    goal:{total:9,done:7,planned:0,working:1,review:1,percent:78},
    roadmap:{title:'Two projects',total:6,done:3,milestones:[
      {title:'Delivery',acceptance:'Builds on both platforms',done:1,tasks:[
        task('Orbit',1,'Build','done','Coder',true,true),
        task('Orbit',2,'Uppgiften är inte tillgänglig','missing',null),
        task('Orbit',3,'Compile','in_progress','Helper'),
      ]},
      {title:'Delivery',acceptance:'Published checks',done:2,tasks:[
        task('Nova',1,'Preview','done','Builder',true),
        task('Nova',2,'Review','done','Reviewer'),
        task('Nova',3,'Verify','review','Reviewer'),
      ]},
    ]},
  };
}

async function openGoals(browser, reducedMotion = 'reduce', locale = 'en') {
  const page = await browser.newPage({
    locale, viewport:{width:390,height:844}, isMobile:true, hasTouch:true, reducedMotion,
  });
  page.setDefaultTimeout(4000);
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  const detail = project();
  const state = {
    first_name:'Alex', jarvis_team:'home', needs:[], feed:[], jarvis:[],
    resources:{mode:'balanced',paused_heavy:false,cpu_temp_label:''},
    teams:[{id:'home',name:'Anton',jarvis:true,launched:true},
      {id:'orbit',name:'Orbit',launched:true,status:'working',unread:0},
      {id:'nova',name:'Nova',launched:true,status:'idle',unread:0}],
  };
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    assert.equal(url.origin, 'https://anton.test');
    if (url.pathname === '/') return route.fulfill({contentType:'text/html; charset=utf-8',body:html});
    if (assets[url.pathname]) return route.fulfill({path:path.join(root, assets[url.pathname])});
    if (url.pathname === '/api/state') return route.fulfill({json:state});
    if (url.pathname === '/api/team') return route.fulfill({json:detail});
    if (url.pathname === '/api/read') return route.fulfill({json:{ok:true}});
    return route.fulfill({status:404});
  });
  await page.goto('https://anton.test/');
  await page.locator('[data-a="open"][data-team="orbit"]').tap();
  await page.locator('[data-a="goal"]').tap();
  await page.locator('.milestones').waitFor();
  return {page,detail,errors};
}

async function collapseAndRefresh(browser) {
  const {page,detail,errors} = await openGoals(browser);
  try {
    const map = page.locator('.goalmap');
    const stage = id => map.locator('.milestones .stage').filter({has:page.locator('[data-step="' + id + '"]')});
    const first = stage('Orbit-1'), second = stage('Nova-1');
    assert.match(await map.locator('.progress').textContent(), /7\/9/);
    assert.match(await map.locator('.milestones > small').textContent(), /3\/6/);
    assert.equal(await map.locator('.milestones article').count(), 6);
    assert.match(await first.textContent(), /Running on Windows/);
    assert.match(await second.textContent(), /Verified by tests.*Deployment unconfirmed/);
    assert.equal(await first.locator('summary').count(), 1, 'a long milestone needs a native disclosure');
    const toggle = first.locator('summary');
    assert.ok((await toggle.boundingBox()).height >= 44, 'touch target is too small');
    await toggle.tap();
    assert.equal(await first.locator('article').first().isVisible(), false);
    assert.equal(await second.locator('article').first().isVisible(), true);
    assert.match(await toggle.innerText(), /1\/3/);
    assert.match(await toggle.innerText(), /Unavailable/, 'a missing step must not disappear silently');
    await toggle.focus();
    const [orbit] = detail.roadmap.milestones;
    orbit.acceptance = 'Changed by another project';
    orbit.tasks[2].owner = 'Reviewer';
    orbit.tasks[2].status = 'review';
    detail.tasks[0] = {n:3,title:'Compile',status:'review',who:'Reviewer'};
    detail.goal.review = 2;
    detail.goal.working = 0;
    detail.roadmap.milestones.reverse();
    await page.evaluate(() => pollTeam());
    assert.equal(await first.locator('article').first().isVisible(), false,
      'the collapsed milestone must follow its tasks, not its index or duplicate title');
    assert.equal(await second.locator('article').first().isVisible(), true);
    assert.equal(await toggle.evaluate(el => document.activeElement === el), true, 'refresh lost keyboard focus');
    await page.keyboard.press('Enter');
    assert.equal(await first.locator('article').first().isVisible(), true);
    assert.match(await first.innerText(), /Orbit #3 · Reviewer · In review/);
    assert.match(await first.innerText(), /Orbit #2 .*Unavailable/);
    const unavailable = first.locator('[data-step="Orbit-2"]');
    assert.equal(await unavailable.innerText(), 'Orbit #2 · Unavailable',
      'a deleted task has no assignment or test evidence, and its host placeholder is not a user title');
    const archived = {...orbit.tasks[1],id:'Archive-2',team:'Saknas',team_missing:false};
    orbit.tasks.push(archived);
    detail.roadmap.total++;
    await page.evaluate(() => pollTeam());
    const link = first.locator('[data-step="Archive-2"]');
    assert.equal(await link.innerText(), 'Saknas #2 · Unavailable', 'preserve an actual project name');
    archived.team_missing = true;
    await page.evaluate(() => pollTeam());
    assert.equal(await link.innerText(), 'Task #2 · The project is no longer available.');
    assert.match(await map.locator('.milestones > small').textContent(), /3\/7/);
    assert.deepEqual(errors, []);
  } finally { await page.close(); }
}

async function uninterruptedProgress(browser) {
  const {page,detail,errors} = await openGoals(browser,'no-preference');
  try {
    await page.waitForFunction(() => document.querySelector('.dial .arc').getAnimations().length === 0);
    detail.roadmap.milestones[0].tasks[2].owner = 'Reviewer';
    detail.tasks[0].who = 'Reviewer';
    const offset = await page.evaluate(async () => {
      await pollTeam();
      return parseFloat(getComputedStyle(document.querySelector('.dial .arc')).strokeDashoffset);
    });
    assert.ok(Math.abs(offset - 22) < 0.1, 'a new owner restarted 78% board progress from ' + (100 - offset) + '%');

    const goal = page.locator('.milestones > [role="progressbar"]');
    assert.equal(await goal.getAttribute('aria-valuenow'), '3');
    assert.equal(await goal.getAttribute('aria-valuemax'), '6');
    detail.tasks[0].status = 'done';
    detail.goal = {total:9,done:8,planned:0,working:0,review:1,percent:89};
    detail.roadmap.done++;
    detail.roadmap.milestones[0].done++;
    detail.roadmap.milestones[0].tasks[2].status = 'done';
    const samples = await page.evaluate(async () => {
      await pollTeam();
      const arc = document.querySelector('.dial .arc');
      const meter = document.querySelector('.milestones > [role="progressbar"]');
      const animations = [arc, meter.firstElementChild].map(el => el.getAnimations()[0]);
      const at = phase => {
        for (const motion of animations) {
          motion.pause();
          motion.currentTime = motion.effect.getTiming().duration * phase;
        }
        return [
          100 - parseFloat(getComputedStyle(arc).strokeDashoffset),
          meter.firstElementChild.getBoundingClientRect().width / meter.getBoundingClientRect().width,
        ];
      };
      return [at(0),at(.5),at(1)];
    });
    const [start,mid,end] = samples;
    assert.ok(Math.abs(start[0]-78)<.1 && Math.abs(start[1]-.5)<.001, JSON.stringify(samples));
    assert.ok(start[0]<mid[0] && mid[0]<end[0] && start[1]<mid[1] && mid[1]<end[1], JSON.stringify(samples));
    assert.ok(Math.abs(end[0]-89)<.1 && Math.abs(end[1]-4/6)<.001, JSON.stringify(samples));
    assert.equal(await goal.getAttribute('aria-valuenow'), '4');
    assert.deepEqual(errors, []);
  } finally { await page.close(); }
}

async function reducedProgress(browser) {
  const {page,errors} = await openGoals(browser, 'reduce', 'ar');
  try {
    await page.setViewportSize({width:320,height:680});
    const result = await page.locator('.goalmap').evaluate(map => {
      const meter = map.querySelector('.milestones > [role="progressbar"]');
      const bounds = meter?.getBoundingClientRect(), fill = meter?.firstElementChild.getBoundingClientRect();
      return {direction:getComputedStyle(map).direction, motions:map.getAnimations({subtree:true}).length,
        overflow:map.scrollWidth - map.clientWidth, width:bounds && fill.width / bounds.width,
        right:bounds && fill.right - bounds.right};
    });
    assert.equal(result.direction, 'rtl');
    assert.equal(await page.locator('[data-step="Orbit-2"]').innerText(), 'Orbit #2 · غير متاح');
    assert.equal(result.motions, 0);
    assert.ok(result.overflow <= 1, JSON.stringify(result));
    assert.ok(Math.abs(result.width - .5) < .001 && Math.abs(result.right) < 1, JSON.stringify(result));
    assert.deepEqual(errors, []);
  } finally { await page.close(); }
}

async function main() {
  for (const engine of [chromium, webkit]) {
    const browser = await engine.launch(engine === chromium ? {channel:'chrome', chromiumSandbox:true} : {});
    try {
      for (const check of [collapseAndRefresh,uninterruptedProgress,reducedProgress]) {
        try {
          await check(browser);
          console.log(engine.name(), check.name, 'passed');
        } catch (error) {
          console.error(engine.name(), check.name, error);
          process.exitCode = 1;
        }
      }
    } finally { await browser.close(); }
  }
}
main().catch(error => { console.error(error); process.exitCode = 1; });
