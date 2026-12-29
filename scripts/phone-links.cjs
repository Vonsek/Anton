// Links between chats, drawn answers and questions on the phone page, with synthetic Windows responses.
// Run with Playwright available on NODE_PATH: node scripts/phone-links.cjs [folder for pictures]
'use strict';
const assert = require('node:assert/strict');
const {readFileSync} = require('node:fs');
const path = require('node:path');
const {chromium, webkit} = require('playwright');

const root = path.resolve(__dirname, '..');
const read = file => readFileSync(path.join(root, file), 'utf8');
const html = read('crates/jarvis-app/mobile/index.html').replace('{{WORDS}}', () => read('locales/translations.json'));
const shots = process.argv[2];

const FIX = 'anton-direct-1a2b3c', NEW = 'anton-direct-9f8e7d', OLD = 'anton-direct-0d0d0d', GONE = 'anton-direct-7c7c7c';
const now = Date.now();
const strip = text => text.replace(/\[([^\]]+)\]\(#anton[^)]*\)/g, '$1');
const linked = `Jag har startat två trådar: **[Fixa exportknappen](#${FIX})** och [Snabba upp <bygget>](#${NEW}/brief-1). Du behöver inte göra något.`;
const odd = `Tidigare: [Resan till Rom](#${OLD}) och [Borta](#${GONE}). [Fixa \`app.js\` och **knappen**](#${FIX}). ` +
  `\`[inte](#${FIX})\` och [webben](https://example.com) och [**rubrik**](#install).`;
const many = (prefix, count) => Array.from({length:count}, (_, i) => ({id:`${prefix}${i}`, from:'Anton', to:'user', text:`Rad ${i}. ${'Lite text. '.repeat(12)}`, at:now - 9e6 + i}));

async function fixture(page) {
  const thread = (id, name) => ({id, name, thread:true, launched:true, last:{from:'Anton', text:'Klart', at:now}});
  const host = {read:[], state:{jarvis_team:'anton-direct', needs:[], feed:[],
    jarvis:[{id:'own', from:'user', to:'lead', text:`Exportknappen är trasig [x](#${FIX})`, at:now - 9e4},
      {id:'answer', from:'Anton', to:'user', text:strip(linked), linked, at:now - 6e4}],
    teams:[{id:'anton-direct', name:'Anton', jarvis:true, launched:true}, thread(FIX, 'Fixa exportknappen')], archived:[OLD]}};
  await page.route('**/*', route => {
    const url = new URL(route.request().url());
    assert.equal(url.origin, 'https://anton.test');
    const json = body => route.fulfill({json:body});
    if (host.offline) return route.abort();
    if (url.pathname === '/') return route.fulfill({contentType:'text/html; charset=utf-8', body:html});
    if (url.pathname === '/glod.js') return route.fulfill({contentType:'text/javascript', body:''});
    if (url.pathname === '/glod-poster.png') return setTimeout(() => route.fulfill({contentType:'image/png', body:readFileSync(path.join(root, 'assets/glod-poster.png'))}).catch(() => {}), 150);
    if (url.pathname === '/api/state') return json(host.state);
    if (url.pathname === '/api/read') return json({ok:true});
    if (url.pathname === '/api/history') return json({team:url.searchParams.get('team'), messages:[
      {id:url.searchParams.get('until'), from:'@anton', to:'lead', text:'Snabba upp bygget.', at:now - 7e4}]});
    if (url.pathname === '/api/team') return json({id:url.searchParams.get('id'), name:'x', members:[], perms:[], messages:[...many('t', host.long || 0),
      {id:'brief', from:'@anton', to:'lead', text:'Laga exportknappen i Safari.', at:now - 7e4},
      {id:'done', from:'Anton', to:'user', text:'Knappen fungerar igen. Svar till Huvudchatt.', linked:`Knappen fungerar igen. Svar till [Huvudchatt](#anton-direct). ${host.long ? `[Den här tråden](#${FIX})` : ''}`, at:now - 5e4}]});
    return route.fulfill({status:404});
  });
  await page.goto('https://anton.test/');
  await page.locator('#search').waitFor();
  await page.click('[data-team="jarvis"][data-a="open"]');
  await page.locator('.chatlink').first().waitFor();
  return host;
}

const title = page => page.locator('.chathead .n').innerText();

async function run(page, name) {
  const host = await fixture(page);
  const shot = async file => { if (shots) await page.screenshot({path:path.join(shots, `${file}-${name}.png`)}); };
  const answer = page.locator('.msg[data-id="answer"]');
  assert.deepEqual(await answer.locator('.chatlink').allInnerTexts(), ['Fixa exportknappen', 'Snabba upp <bygget>']);
  assert.equal(await page.locator('.msg.me .chatlink').count(), 0, "the owner's own text became a link");
  await shot('mobil-lankar');

  // The card under the answer leads to the same place as the link in it.
  assert.deepEqual(await answer.locator('.tcard .n').allInnerTexts(), ['Fixa exportknappen'], 'a thread the phone does not know got a card');
  assert.match(await answer.locator('.tcard .l').innerText(), /^Klart · /);
  await answer.locator('.tcard').click();
  await page.locator('.msg[data-id="done"]').waitFor();
  await page.click('[data-a="back"]');
  await answer.waitFor();
  await page.click('text=Fixa exportknappen');
  await page.locator('.msg[data-id="done"]').waitFor();
  assert.equal(await title(page), 'Fixa exportknappen');
  assert.equal(new URL(page.url()).hash, '', 'a link changed the address of the page');
  await shot('mobil-trad');
  // Back leads to the chat with the link, and from there to the list.
  await page.click('[data-a="back"]');
  await answer.waitFor();
  assert.equal(await title(page), 'Anton');
  // The thread links back to the main chat.
  await page.click('text=Fixa exportknappen');
  await page.click('.msg[data-id="done"] .chatlink');
  await answer.waitFor();
  await page.click('[data-a="back"]');
  await page.locator('.msg[data-id="done"]').waitFor();
  await page.click('[data-a="back"]');
  await page.locator('#search').waitFor();

  // Code and bold text in and around links.
  const own = host.state.jarvis;
  host.state = {...host.state, jarvis:[...many('m', 30), ...own, {id:'odd', from:'Anton', to:'user', text:strip(odd), linked:odd, at:now - 5e4}, ...many('n', 20)]};
  await page.click('[data-team="jarvis"][data-a="open"]');
  const row = page.locator('.msg[data-id="odd"]');
  await row.waitFor({state:'attached', timeout:15000});
  assert.deepEqual(await row.locator('.chatlink').allInnerTexts(), ['Resan till Rom', 'Borta', 'Fixa app.js och knappen']);
  assert.deepEqual([await row.locator('.chatlink code').innerText(), await row.locator('.chatlink strong').innerText()], ['app.js', 'knappen']);
  assert.equal(await row.locator('strong', {hasText:'rubrik'}).count(), 1, 'bold text in another link was left as it is');
  assert.match(await row.innerText(), /\[inte\]\(#anton-direct-1a2b3c\)/, 'code was changed');
  assert.equal(await row.locator('a.web').getAttribute('href'), 'https://example.com/');
  assert.match(await row.innerText(), /webben och \[rubrik\]\(#install\)/);
  assert.deepEqual(await page.locator('.tcard .n').allInnerTexts(), ['Resan till Rom', 'Fixa exportknappen'], 'a thread has one card, under the newest answer about it');

  // A link that leads nowhere says why and leaves the reader where they were.
  const says = async (link, text) => {
    await row.locator('.chatlink', {hasText:link}).click();
    await page.waitForFunction(text => document.querySelector('#toast.show')?.innerText === text, text);
    assert.equal(await title(page), 'Anton');
  };
  await says('Resan till Rom', 'Tråden är arkiverad');
  await says('Borta', 'Samtalet finns inte längre');
  host.offline = true;
  await says('Borta', 'Frånkopplad');
  host.offline = false;

  // A thread opens at its newest message, and Back returns to where the reader was.
  const scroll = () => page.locator('#thread').evaluate(t => ({top:Math.round(t.scrollTop), left:Math.round(t.scrollHeight - t.scrollTop - t.clientHeight)}));
  host.long = 40;
  await row.locator('.chatlink', {hasText:'app.js'}).scrollIntoViewIfNeeded();
  const read = await scroll();
  assert.ok(read.top > 100 && read.left > 100, JSON.stringify(read));
  await row.locator('.chatlink', {hasText:'app.js'}).click();
  await page.locator('.msg[data-id="done"]').waitFor();
  await page.waitForTimeout(400); // The picture beside the name arrives late.
  assert.ok((await scroll()).left < 3, 'the thread did not open at its newest message');
  // A link to the chat itself does not forget the way back.
  await page.click('.msg[data-id="done"] .chatlink:has-text("Den här tråden")');
  await page.locator('.msg[data-id="done"]').waitFor();
  await page.locator('#thread').evaluate(t => { t.scrollTop = 300; });
  await page.click('[data-a="back"]');
  await row.waitFor();
  assert.ok(Math.abs((await scroll()).top - read.top) < 3, `Back went to ${JSON.stringify(await scroll())}, not ${JSON.stringify(read)}`);
  // From the end of a chat, Back shows its newest message, also after reading further up in the thread.
  await page.locator('#thread').evaluate(t => { t.scrollTop = 0; });
  await page.click('[data-a="back"]');
  await page.locator('#search').waitFor();
  host.long = 0;
  host.state = {...host.state, jarvis:own};
  await page.locator('[data-team="jarvis"][data-a="open"]').click();
  await page.locator('.msg[data-id="odd"]').waitFor({state:'detached', timeout:15000});

  // A thread that has just started is fetched first, and the link leads to its message.
  host.state = {...host.state, teams:[...host.state.teams, {id:NEW, name:'Snabba upp <bygget>', thread:true, launched:true}]};
  await page.locator('.chatlink', {hasText:'Snabba upp'}).focus();
  await page.keyboard.press('Enter');
  await page.locator('.thread.history .msg[data-id="brief-1"]').waitFor();
  assert.equal(await title(page), 'Snabba upp <bygget>');

  // A thread that waits for a quota says so in the list, until it has written something.
  const why = 'Väntar på kvot till 15:00';
  const held = last => host.state = {...host.state, teams:host.state.teams.map(t => t.id === NEW ? {...t, waits:why, last} : t)};
  held({from:'user', text:'Bygg <om> allt', at:now});
  await page.click('[data-a="back"]'); // To the chat with the link, and from there to the list.
  await page.locator('.chatlink', {hasText:'Snabba upp'}).waitFor();
  await page.click('[data-a="back"]');
  const preview = page.locator(`.chat-row[data-team="${NEW}"] .cr-prev`);
  await preview.filter({hasText:why}).waitFor({timeout:15000});
  assert.equal(await preview.textContent(), why);
  held({from:'Anton', text:'Klart nu', at:now});
  await preview.filter({hasText:'Klart nu'}).waitFor({timeout:15000});
}

const rich = ['## Rubrik', '', 'Text med *kursiv*, _också_, snake_case_namn och 2*3*4.', '', '1. Ett', '   - Under', '2. Två', '',
  '| A | B |', '|:--|--:|', '| `a|b` | 2 |', '| \\| | **3** |', '', '```sh', 'rm -- "<b>" ' + 'x'.repeat(200), '# inte rubrik', '```', '',
  '<img src=x onerror="window.hacked=1"> <script>window.hacked=1</script> [x](javascript:window.hacked=1) [y](data:text/html,hej)',
  '![bild](https://example.com/bild.png "x") ![bild](https://example.com/bild.png) https://example.com/a_(b). (https://example.com/c)',
  '[z](https://example.com/"onmouseover="window.hacked=1)', '', '```', 'inte klar'].join('\n');
const question = {id:'ask', question:'Boka <tåget> 08:12?', recommended:true, at:now - 5e4, options:[{label:'Boka $& nu', detail:'1 240 kr'}, {label:'Vänta', detail:''}]};

async function answers(page) {
  const host = await fixture(page);
  const requests = [];
  page.on('request', request => requests.push(request.url()));
  host.state = {...host.state, jarvis:[...host.state.jarvis, {id:'rich', from:'Anton', to:'user', text:rich, at:now - 4e4}]};
  const row = page.locator('.msg[data-id="rich"]');
  await row.waitFor({state:'attached', timeout:15000});
  assert.equal(await row.locator('h3').innerText(), 'Rubrik');
  assert.deepEqual(await row.locator('em').allInnerTexts(), ['kursiv', 'också']);
  assert.equal(await row.locator('ol > li > ul > li').innerText(), 'Under');
  assert.equal(await row.locator('ol > li').count(), 2);
  assert.deepEqual(await row.locator('td').allInnerTexts(), ['a|b', '2', '|', '3']);
  const code = await row.locator('pre code').allTextContents();
  assert.deepEqual([code[0].split('\n')[1], code[1]], ['# inte rubrik', 'inte klar'], 'code changed, or a block that is not finished was left out');
  // Nothing in a message becomes markup, runs or is fetched.
  assert.equal(await row.locator('.md img, .md script, .md b, .md [onerror], .md [onmouseover]').count(), 0);
  assert.equal(await page.evaluate(() => window.hacked), undefined);
  for (const link of await row.locator('a').evaluateAll(all => all.map(a => ({href:a.href, rel:a.rel, target:a.target})))) {
    assert.match(link.href, /^https:\/\/example\.com\//);
    assert.deepEqual([link.rel, link.target], ['noopener noreferrer', '_blank']);
  }
  assert.ok((await row.locator('a').evaluateAll(all => all.map(a => a.href))).includes('https://example.com/a_(b)'));
  assert.ok((await row.locator('a').evaluateAll(all => all.map(a => a.href))).includes('https://example.com/c'));
  assert.ok(!requests.some(url => url.includes('example.com')), 'a picture in a message was fetched');
  assert.ok(await page.evaluate(() => document.querySelector('#thread').scrollWidth <= innerWidth), 'wide code made the page wide');
  // A refresh draws only what is new, and keeps how far code is scrolled.
  const wide = row.locator('pre').first();
  await wide.evaluate(el => { el.scrollLeft = 90; window.drawnBefore = el; });
  host.state = {...host.state, jarvis:[...host.state.jarvis, {id:'more', from:'Anton', to:'user', text:'Mer', at:now - 3e4}]};
  await page.locator('.msg[data-id="more"]').waitFor({state:'attached', timeout:15000});
  assert.deepEqual(await wide.evaluate(el => [el === window.drawnBefore, el.scrollLeft]), [true, 90]);
  // Long marks without an end must not make the page slow.
  const slowest = await page.evaluate(() => Math.max(...['*', '**a ', '_a ', '[', '`', '|-', '> ', '- ', '~~~', 'https://a('].map(part => {
    const text = part.repeat(20000 / part.length), start = performance.now();
    blocks(text.split('\n'), document.createElement('div'));
    return performance.now() - start;
  })));
  assert.ok(slowest < 400, 'drawing took ' + slowest + ' ms');

  // A question has its answers as buttons. One tap sends exactly the answer it shows, once.
  const sent = [];
  let refuse = true;
  await page.route('**/api/say', async route => {
    sent.push({...route.request().postDataJSON(), key:await route.request().headerValue('Idempotency-Key')});
    return refuse ? route.fulfill({status:503, json:{error:'Upptagen'}}) : route.fulfill({json:{ok:true, message_id:'mine'}});
  });
  await page.fill('#in-jarvis', 'Mitt utkast');
  const teams = host.state.teams;
  host.state = {...host.state, jarvis:[...host.state.jarvis, {id:'ask', from:'Anton', to:'user', text:'Boka <tåget> 08:12?\n\n1. Boka $& nu: 1 240 kr\n2. Vänta', at:now - 2e4}],
    teams:[{...teams[0], asks:[question]}, ...teams.slice(1)]};
  const asked = page.locator('.msg[data-id="ask"]'), options = asked.locator('.opt');
  await options.first().waitFor({timeout:15000});
  assert.equal(await asked.locator('.md').innerText(), 'Boka <tåget> 08:12?', 'the answers were shown twice');
  assert.deepEqual(await options.locator('b').allInnerTexts(), ['Boka $& nu', 'Vänta']);
  for (const box of await options.evaluateAll(all => all.map(el => el.getBoundingClientRect().height))) assert.ok(box >= 44);
  // The answers have moved because a message came above them: this tap was meant for something else.
  await page.evaluate(async () => {
    const button = document.querySelectorAll('.opt')[1];
    S.jarvis.at(-2).text += '\n\nEn rad till\n\nOch en';
    document.querySelector('#thread').scrollTop = 0;
    render();
    document.querySelectorAll('.opt')[1].click();
  });
  assert.equal(sent.length, 0, 'an answer that had just moved was sent');
  // Nor when the question has only just turned up under the finger.
  await page.evaluate(() => {
    const teams = S.teams;
    S.teams = teams.map(t => ({...t, asks:[]}));
    needMoved = 0;
    render();
    S.teams = teams;
    needMoved = 0;
    render();
    document.querySelector('.opt').click();
  });
  assert.equal(sent.length, 0, 'an answer that had just turned up was sent');
  await page.waitForTimeout(600);
  await options.first().click();
  await page.locator('#toast.err').filter({hasText:'Upptagen'}).waitFor();
  refuse = false;
  await page.waitForTimeout(600);
  await options.first().click();
  await options.first().waitFor({state:'detached'});
  const text = '> Boka <tåget> 08:12?\n\nBoka $& nu';
  assert.deepEqual(sent.map(s => [s.text, s.ask]), [[text, 'ask'], [text, 'ask']]);
  assert.ok(sent[0].key && sent[0].key === sent[1].key, 'a repeated answer could arrive twice');
  assert.equal(await page.inputValue('#in-jarvis'), 'Mitt utkast', 'an answer took the draft');
  // On the first page the question comes before everything else.
  host.state = {...host.state, teams:[{...teams[0], asks:[{...question, id:'next', question:'Nästa fråga?'}]}, ...teams.slice(1)]};
  await page.click('[data-a="back"]');
  await page.locator('.need .opt').first().waitFor({timeout:15000});
  assert.deepEqual(await page.evaluate(() => {
    const top = el => document.querySelector(el).getBoundingClientRect().top;
    return [top('.need') < top('#search'), top('.need') < 200, document.querySelectorAll('.opt').length];
  }), [true, true, 2]);
}

async function main() {
  const failures = [];
  for (const engine of [chromium, webkit]) {
    const browser = await engine.launch(engine === chromium ? {channel:'chrome', chromiumSandbox:true} : {});
    try {
      for (const colorScheme of ['light', 'dark']) {
        const name = engine.name() + '-' + colorScheme;
        for (const check of [run, answers]) {
          const page = await browser.newPage({locale:'sv', viewport:{width:375, height:812}, deviceScaleFactor:2, isMobile:true, hasTouch:true, reducedMotion:'reduce', colorScheme});
          page.setDefaultTimeout(4000);
          const errors = [];
          page.on('pageerror', e => errors.push(e.message));
          try {
            await check(page, name);
            assert.deepEqual(errors, []);
            console.log(name, check.name, 'passed');
          } catch (error) {
            failures.push(name + ' ' + check.name);
            console.error(name, check.name, error.message);
          } finally { await page.close(); }
        }
      }
    } finally { await browser.close(); }
  }
  assert.deepEqual(failures, []);
}
main().catch(error => { console.error(error); process.exitCode = 1; });
