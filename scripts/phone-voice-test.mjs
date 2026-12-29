// Node harness for the phone page's conversation mode races. It loads the real script from
// crates/jarvis-app/mobile/index.html with small DOM/audio stubs and runs the actual
// startConv/onaudioprocess/finishConv/send paths.
//
// Run: node scripts/phone-voice-test.mjs
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const html = fs.readFileSync(path.join(root, 'crates/jarvis-app/mobile/index.html'), 'utf8');
const script = html.match(/<script>([\s\S]*?)<\/script>/)[1].replace('{{KEY}}', 'testkey');

function el() {
  return {
    innerHTML: '', textContent: '', className: '', value: '', style: {}, dataset: {},
    selectionStart: 0, scrollHeight: 0, scrollTop: 0, clientHeight: 0,
    classList: { add() {}, remove() {}, toggle() {} },
    setAttribute() {}, focus() {}, setSelectionRange() {}, click() {},
    addEventListener() {}, closest() { return null; },
    querySelector() { return null; }, querySelectorAll() { return []; },
    getBoundingClientRect() { return { top: 0, bottom: 44, width: 390, height: 44 }; },
  };
}

const catalog = fs.readFileSync(path.join(root, 'locales/translations.json'), 'utf8');
function makeEnv(reducedMotion = false, holdTeams = false, stored = {speak: '1'}) {
  const timers = [], teamRequests = [], reloads = {count: 0};
  const stateRequests = [];
  const elements = new Map();
  const listeners = { click: [], input: [], change: [], visibilitychange: [] };
  const doc = {
    hidden: false, activeElement: null,
    querySelector: s => { if (!elements.has(s)) elements.set(s, el()); return elements.get(s); },
    querySelectorAll: () => [],
    documentElement: {},
    getElementById: id => id === 'catalog' ? {textContent: catalog} : null,
    addEventListener: (name, fn) => { (listeners[name] ||= []).push(fn); },
  };
  const speech = {
    speaking: false, pending: false,
    // A cancelled utterance may never send an end event.
    cancel() { this.speaking = this.pending = false; },
    getVoices: () => [],
    speak(u) { this.speaking = true; u.onstart?.(); },
  };
  const utterances = [];
  class Utterance { constructor(text) { this.text = text; utterances.push(this); } }
  let proc = null;
  class FakeAudioContext {
    constructor() { this.sampleRate = 16000; this.destination = {}; }
    createMediaStreamSource() {
      if (media.failSetup) throw new Error('simulated unavailable audio graph');
      return { connect() {} };
    }
    createScriptProcessor() {
      proc = { connect() {}, disconnect() {}, onaudioprocess: null };
      return proc;
    }
    close() {}
  }
  const tracks = [];
  const media = { getUserMedia: null };
  const navigator = { language: 'sv-SE', mediaDevices: { getUserMedia: (...a) => media.getUserMedia(...a) } };
  const window = {
    speechSynthesis: speech, AudioContext: FakeAudioContext, webkitAudioContext: FakeAudioContext,
    addEventListener: (name, fn) => { (listeners[name] ||= []).push(fn); },
  };

  const sent = [];
  const requests = [];
  const replies = new Map();
  let voicePending = [];
  const state = {
    jarvis: [], needs: [], feed: [], jarvis_team: 'jarvis', now: 1,
    teams: [
      { id: 'A', name: 'Alpha', jarvis: false, launched: true, unread: 0, members: 1 },
      { id: 'B', name: 'Beta', jarvis: false, launched: true, unread: 0, members: 1 },
    ],
  };
  const okJson = v => Promise.resolve({ ok: true, json: async () => v });
  const fetchMock = (url, opts = {}) => {
    const u = String(url);
    requests.push({ url: u, opts });
    if (replies.has(u)) {
      const json = replies.get(u);
      replies.delete(u);
      return Promise.resolve({ok:true, status:200, json});
    }
    if (u.startsWith('/api/voice')) {
      return new Promise(resolve => {
        voicePending.push((payload, ok = true, status = 200) => resolve({ ok, status, json: async () => payload }));
      });
    }
    if (u === '/api/edit') return okJson({ok:true});
    if (u === '/api/stop-work') return okJson({ok:true, message:'', stopped:2});
    if (u.startsWith('/api/say')) {
      sent.push({ url: u, body: JSON.parse(opts.body || '{}') });
      return okJson({ ok: true, message: 'Skickat' });
    }
    if (u.startsWith('/api/state')) {
      if (stateRequests.active) return new Promise(resolve => stateRequests.push(json => resolve(okJson(json))));
      return okJson(state);
    }
    if (u.startsWith('/api/team')) {
      const id = new URL(u, 'https://anton.test').searchParams.get('id');
      const detail = { id, messages: [], perms: [], members: [], name: id === 'A' ? 'Alpha' : 'Beta' };
      if (!holdTeams) return okJson(detail);
      return new Promise(resolve => teamRequests.push((text, extra = {}) => resolve(okJson({
        ...detail, messages: [{ id: text, from: 'lead', to: 'user', text, at: 1 }], ...extra,
      }))));
    }
    return okJson({ ok: true, message: 'Klart' });
  };

  const sandbox = {
    crypto: globalThis.crypto, AbortController, getComputedStyle: () => ({maxHeight: '140px'}),
    matchMedia: () => ({ matches: reducedMotion }),
    document: doc, window, navigator, speechSynthesis: speech, SpeechSynthesisUtterance: Utterance,
    location: { search: '', reload() { reloads.count++; } }, history: { replaceState() {} }, localStorage: { getItem: key => key === 'conv' ? '1' : stored[key] ?? null, setItem(key, value) { stored[key] = value; } },
    fetch: fetchMock, setTimeout: (fn) => { return 0; }, clearTimeout() {}, setInterval: fn => timers.push(fn), scrollTo() {},
    CSS: { escape: s => s }, Blob, Float32Array, Int16Array, ArrayBuffer, DataView, Math, Date, JSON, Promise,
    Error, String, Number, Object, Array, RegExp, console,
  };
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  const exportTail = `\n;globalThis.__phone = {
    bindMic, Sound, get rec(){return rec}, get conv(){return conv}, get convGen(){return convGen}, get convOn(){return convOn}, set convOn(v){convOn=v},
    get view(){return view}, set view(v){view=v}, get teamId(){return teamId}, set teamId(v){teamId=v},
    get drafts(){return drafts}, get attached(){return attached}, get convStarting(){return convStarting},
    searchList(q, state) { searchQ = q; S = state; return renderList(); },
    select(m) { chooseMessage(m); }, bubbles, openChat, poll, pollTeam, finishConv, stopConv, startConv, send, convCancelPending, convTarget,
    get kept(){return kept}
  };`;
  vm.runInContext(script + exportTail, sandbox);
  return {
    doc, timers, reloads, stored, phone: sandbox.__phone, sent, requests, teamRequests, stateRequests, state, media, tracks, speech, utterances,
    replyOnce(url, json) { replies.set(url, json); },
    tap(dataset) { for (const listener of listeners.click) listener({ target: { closest: () => ({dataset}) } }); },
    hide() { doc.hidden = true; for (const fn of listeners.visibilitychange) fn(); },
    pagehide() { for (const fn of listeners.pagehide || []) fn(); },
    emit(name, event = {}) { for (const fn of listeners[name] || []) fn(event); },
    get proc() { return proc; },
    voicePending,
    resolveVoice(payload, ok = true, status = ok ? 200 : 400) { const f = voicePending.shift(); assert(f, 'expected a pending /api/voice request'); f(payload, ok, status); },
    makeStream() {
      const track = { stopped: false, stop() { this.stopped = true; } };
      tracks.push(track);
      return { getTracks: () => [track] };
    },
  };
}

const tick = () => new Promise(r => setImmediate(r));
async function settle(n = 4) { for (let i = 0; i < n; i++) await tick(); }

function feedChunk(env, seconds, level) {
  const n = Math.round(16000 * seconds);
  const arr = new Float32Array(n);
  if (level) arr.fill(level);
  env.proc.onaudioprocess({ inputBuffer: { getChannelData: () => arr } });
}
async function startUtterance(env, seconds = 0.2) {
  // SPEECH threshold is 120 ms: two 100 ms loud chunks start an utterance.
  feedChunk(env, 0.1, 0.1);
  feedChunk(env, 0.1, 0.1);
  await settle();
}
async function endUtterance(env) {
  for (let i = 0; i < 7; i++) feedChunk(env, 0.2, 0); // > 1200 ms pause triggers finishConv
  await settle();
}

async function newConversation() {
  const env = makeEnv();
  env.media.getUserMedia = async () => env.makeStream();
  await env.phone.openChat('A');
  await settle();
  env.phone.convOn = true;
  await env.phone.startConv();
  await settle();
  assert(env.proc, 'conversation start created a processor');
  return env;
}

// 1. Switching A -> B while Whisper is delayed must not send A's speech to B (stale session
//    is cancelled on navigation), and the bound destination was A when the utterance began.
{
  const env = await newConversation();
  env.phone.drafts['A'] = 'utkast A';
  env.phone.attached['A'] = [{ name: 'fil.txt', path: '/tmp/fil.txt' }];
  await startUtterance(env);
  assert.equal(env.phone.conv.target, 'A', 'destination is bound when the utterance starts');
  await endUtterance(env);
  assert.equal(env.voicePending.length, 1, 'finishConv asked the PC to transcribe');
  await env.phone.openChat('B');
  await settle();
  env.resolveVoice({ text: 'från A' });
  await settle();
  assert.equal(env.sent.length, 0, 'A -> B navigation cancelled the stale send (nothing sent to B)');
  assert.equal(env.phone.drafts['A'], 'utkast A', 'conversation did not consume the draft');
  assert.deepEqual(env.phone.attached['A'], [{ name: 'fil.txt', path: '/tmp/fil.txt' }]);

  // A new utterance in B goes to B and still leaves drafts/attachments alone.
  env.phone.drafts['B'] = 'utkast B';
  env.phone.attached['B'] = [{ name: 'b.txt', path: '/tmp/b.txt' }];
  await startUtterance(env);
  assert.equal(env.phone.conv.target, 'B', 'the next utterance binds to the new chat');
  await endUtterance(env);
  assert.equal(env.voicePending.length, 1);
  env.resolveVoice({ text: 'från B' });
  await settle();
  assert.equal(env.sent.length, 1);
  assert.equal(env.sent[0].body.team, 'B');
  assert.equal(env.sent[0].body.text, 'från B');
  assert.equal(env.phone.drafts['B'], 'utkast B', 'voice send keeps the draft');
  assert.deepEqual(env.phone.attached['B'], [{ name: 'b.txt', path: '/tmp/b.txt' }], 'voice send keeps attachments');
  env.phone.stopConv();
}

// 2. Stopping conversation while Whisper is pending must drop the late result.
{
  const env = await newConversation();
  await startUtterance(env);
  await endUtterance(env);
  assert.equal(env.voicePending.length, 1);
  env.phone.stopConv();
  env.resolveVoice({ text: 'sent svar' });
  await settle();
  assert.equal(env.sent.length, 0, 'stopping while awaiting transcription must not send');
  assert.equal(env.phone.conv, null);
}

// 3. A pending getUserMedia permission prompt must not start a session after stop/navigation.
{
  const env = makeEnv();
  let resolveMedia;
  env.media.getUserMedia = () => new Promise(r => { resolveMedia = r; });
  await env.phone.openChat('A');
  env.phone.convOn = true;
  const starting = env.phone.startConv();
  await settle();
  assert(env.phone.convStarting !== 0, 'startConv remembers the pending request');
  env.phone.stopConv();
  const stream = env.makeStream();
  resolveMedia(stream);
  await starting;
  await settle();
  assert.equal(env.phone.conv, null, 'cancelled getUserMedia must not create a session');
  assert.equal(env.tracks[0].stopped, true, 'the late microphone stream is closed');
  assert.equal(env.proc, null, 'no audio processor was built for the cancelled stream');
}

// 4. Navigation while getUserMedia is pending also cancels the late stream.
{
  const env = makeEnv();
  let resolveMedia;
  env.media.getUserMedia = () => new Promise(r => { resolveMedia = r; });
  await env.phone.openChat('A');
  env.phone.convOn = true;
  const starting = env.phone.startConv();
  await settle();
  await env.phone.openChat('B');
  const stream = env.makeStream();
  resolveMedia(stream);
  await starting;
  await settle();
  assert.equal(env.phone.conv, null, 'navigation cancelled the pending microphone request');
  assert.equal(env.phone.convOn, false, 'cancelled permission request must turn the button off');
  assert.equal(env.tracks[0].stopped, true, 'the late stream is stopped');
}

// 5. The typed send button still clears drafts/attachments (voice uses deliverVoice).
{
  const env = makeEnv();
  await env.phone.openChat('A');
  env.phone.drafts['A'] = 'skrivet';
  env.phone.attached['A'] = [{ name: 'x', path: '/x' }];
  await env.phone.send('A', 'skrivet');
  assert.equal(env.sent.length, 1);
  assert.equal(env.sent[0].body.text, 'skrivet');
  assert.equal(env.phone.drafts['A'], '', 'typed send still consumes the draft');
  assert.equal(env.phone.attached['A'].length, 0, 'typed send still consumes attachments');
}

// 6. A reload cannot resume a microphone stream from an earlier page.
assert.equal(makeEnv().phone.convOn, false, 'a stale preference cannot show a live microphone');
// 7. Search by display name keeps the original chat ID.
{
  const env = makeEnv();
  const result = env.phone.searchList('Anton', env.state);
  assert.match(result, /data-team="jarvis"[^>]*>[^]*>Anton<\/span>/, 'search by display name must keep the original chat ID');
}

// 8. A new chat enters once. A status refresh must not replay it.
for (const reduced of [false, true]) {
  const { doc, phone, state } = makeEnv(reduced);
  await settle();
  const main = doc.querySelector('#main');
  const lookup = doc.querySelector;
  doc.querySelector = s => s === '#thread' && !main.innerHTML.includes('id="thread"') ? null : lookup(s);
  let arrivals = 0;
  main.animate = () => { arrivals++; };
  await phone.openChat('jarvis');
  assert.equal(arrivals, reduced ? 0 : 1);
  state.jarvis.push({ from: 'lead', text: 'Hej', at: Date.now() });
  await phone.openChat('jarvis');
  assert.equal(arrivals, reduced ? 0 : 1, 'same chat should stay still');
}
// 9. The landing page writes to Anton without selecting a team first.
{
  const { doc, phone, sent } = makeEnv();
  await settle();
  const landing = doc.querySelector('#main').innerHTML;
  assert.ok(landing.includes('Prata med Anton') && landing.indexOf('Prata med Anton') < landing.indexOf('Alpha'));
  await phone.send('jarvis', 'Vad händer?');
  assert.equal(sent[0].body.text, 'Vad händer?');
  assert.ok(!('team' in sent[0].body));
  assert.equal(phone.view, 'chat');
  assert.equal(phone.teamId, 'jarvis');
}
// 10. The hero uses the signed-in snapshot, with a usable path to the lead and to Anton.
{
  const { doc, phone, state } = makeEnv();
  state.first_name = 'Alex<';
  state.teams[0].phase = 'Analyserar';
  await settle();
  const landing = doc.querySelector('#main').innerHTML;
  assert.match(landing, /Alex&lt;/);
  assert.ok(landing.includes('data-team="A"'));
  assert.equal(doc.querySelector('#glod').dataset.phase, 'Analyserar');
  await phone.openChat('jarvis');
  assert.equal(doc.querySelector('#glod').className, 'mini');
  await phone.openChat('A');
  assert.equal(doc.querySelector('#glod').hidden, true);
}
// 11. Replies from Anton reach the page as escaped text. phone-links.cjs checks how they are drawn.
{
  const {phone} = makeEnv();
  phone.teamId = 'jarvis';
  const reply = phone.bubbles([{from:'Anton', text:'**Resultat**\n- Test <b>ok</b>', at:Date.now()}]);
  assert.match(reply, /<div class="md">\*\*Resultat\*\*\n- Test &lt;b&gt;ok&lt;\/b&gt;<\/div>/);
  const own = phone.bubbles([{from:'user',text:'**Test**',at:Date.now()}]);
  assert.ok(own.includes('**Test**'));
}

{
  const {phone, sent, requests, doc} = makeEnv();
  await settle();
  await phone.openChat('jarvis');
  const mine = {id:'owner', from:'user',text:'Före',at:10};
  const reply = {id:'anton', from:'lead',text:'Två saker',at:11};
  const markup = phone.bubbles([mine,reply]);
  assert.match(markup,/Redigera/);
  assert.match(markup,/Svara/);
  assert.doesNotMatch(phone.bubbles([{...reply,text:'⚡ Hej'}]),/Snabbsvar|⚡/);
  phone.drafts.jarvis = 'Mitt utkast';
  phone.select(mine);
  assert.equal(phone.drafts.jarvis,'Före');
  await phone.send('jarvis','Efter');
  assert.equal(phone.drafts.jarvis,'Mitt utkast');
  assert.equal(sent.length,0);
  assert.equal(JSON.parse(requests.find(r=>r.url==='/api/edit').opts.body).expected,'Före');
  phone.select(reply);
  assert.notEqual(doc.querySelector('#toast').className,'show','save toast covers the selected quote');
  await phone.send('jarvis','Visa mig');
  assert.equal(sent[0].body.text,'> Anton: Två saker\n\nVisa mig');
}

// A delayed global state request must not replace a more recent conversation.
{
  const {phone, doc, state, stateRequests} = makeEnv();
  await settle();
  await phone.openChat('jarvis');
  await settle();
  stateRequests.active = true;
  const first = phone.poll(), second = phone.poll();
  const reply = text => ({...state, jarvis: [{id:text, from:'Anton', text, at:2}]});
  stateRequests[1](reply('Current state'));
  await second;
  stateRequests[0](reply('Stale state'));
  await first;
  const html = doc.querySelector('#main').innerHTML;
  assert.ok(html.includes('Current state') && !html.includes('Stale state'), 'state moved backwards');
}
// Messages that the page already has stay out of the answer, and it never shows an old list.
{
  const {phone, doc, state, stateRequests, teamRequests, requests} = makeEnv(false, true);
  const asked = path => requests.filter(r => r.url.startsWith(path)).at(-1).opts.headers['X-Anton-Have'];
  const shows = text => doc.querySelector('#main').innerHTML.includes(text);
  const {jarvis, ...rest} = state;
  const list = (text, chat) => ({...rest, chat, jarvis:[{id:text, from:'Anton', to:'user', text, at:2}]});
  await settle();
  assert.equal(asked('/api/state'), 'none', 'a page without messages must get them all');
  await phone.openChat('jarvis');
  stateRequests.active = true;
  const answer = async (...answers) => {
    const from = stateRequests.length, polls = answers.map(() => phone.poll());
    const have = asked('/api/state');
    for (const [i, reply] of answers.map((reply, i) => [i, reply]).sort((a, b) => a[1].turn - b[1].turn)) {
      stateRequests[from + i](reply.json);
      await polls[i];
    }
    return have;
  };
  const once = json => answer({json, turn:0});
  assert.equal(await once(list('First', 'm1')), 'none');
  assert.equal(await once({...rest, chat:'m1'}), 'm1');
  assert.ok(shows('First'), 'an answer without messages emptied the chat');
  assert.equal(await once(list('Edited', 'm2')), 'm1');
  assert.ok(shows('Edited') && !shows('First'));
  // Two answers under way: the short one speaks of the list that was shown when it was asked for.
  await answer({json:list('Newest', 'm3'), turn:1}, {json:{...rest, chat:'m2'}, turn:0});
  assert.ok(shows('Edited'));
  assert.equal(await once(list('Newest', 'm3')), 'm2', 'the page must name the list it shows');
  assert.ok(shows('Newest'));
  // A short answer that does not fit is refused. The messages on screen and their mark stay.
  await once({...rest, chat:'another'});
  assert.ok(shows('Newest'));
  assert.equal(doc.querySelector('#dot').className, 'dot bad');
  assert.equal(await once({...rest, chat:'m3'}), 'm3');
  assert.equal(doc.querySelector('#dot').className, 'dot ok');
  // An Anton that knows nothing of marks.
  await once({...rest, jarvis:[]});
  assert.ok(!shows('Newest'));
  assert.equal(await once(list('Back', 'm4')), 'none');
  stateRequests.active = false;

  const first = phone.openChat('A');
  assert.equal(asked('/api/team'), 'none');
  teamRequests[0]('In A', {chat:'a1'});
  await first;
  const again = phone.pollTeam();
  assert.equal(asked('/api/team'), 'a1');
  teamRequests[1]('', {chat:'a1', messages:undefined});
  await again;
  assert.ok(shows('In A'));
  const second = phone.openChat('B');
  assert.equal(asked('/api/team'), 'none', 'the messages of another chat were named');
  teamRequests[2]('In B', {chat:'b1'});
  await second;
  assert.ok(shows('In B') && !shows('In A'));
}
// On a slow link the timers wait for their last answer. Opening a chat still asks at once.
{
  const {phone, timers, stateRequests, teamRequests} = makeEnv(false, true);
  await settle();
  const everyTimer = async () => { for (const fire of timers) fire(); await settle(); };
  const first = phone.openChat('A');
  teamRequests[0]('First');
  await first;
  stateRequests.active = true;
  for (let i = 0; i < 4; i++) await everyTimer();
  assert.equal(stateRequests.length, 1, 'state requests piled up');
  assert.equal(teamRequests.length, 2, 'project requests piled up');
  const second = phone.openChat('B');
  assert.equal(teamRequests.length, 3, 'opening a chat had to wait for a slow answer');
  await everyTimer();
  assert.equal(teamRequests.length, 4, 'a slow answer for A held up the refresh of B');
  teamRequests[2]('Second');
  await second;
  stateRequests[0]({});
  teamRequests[3]('Third');
  await settle();
  await everyTimer();
  assert.equal(stateRequests.length, 2, 'the timer stopped after a broken answer');
  assert.equal(teamRequests.length, 5);
}
// The goal view has to refresh its own board while it stays on screen.
{
  const {phone, tap, doc, teamRequests, requests} = makeEnv(false, true);
  await settle();
  const open = phone.openChat('A');
  const board = done => ({goal:{ done, total:4, percent:25 * done, review:0, planned:4 - done, working:0 }});
  teamRequests[0]('First', board(1));
  await open;
  tap({ a:'goal' });
  assert.equal(teamRequests.length, 2, 'opening a roadmap must refresh the board');
  teamRequests[1]('Second', board(2));
  await settle();
  assert.ok(doc.querySelector('#main').innerHTML.includes('50%'));
  const update = phone.pollTeam();
  teamRequests[2]('Third', board(3));
  await update;
  assert.ok(doc.querySelector('#main').innerHTML.includes('75%'));
  assert.equal(requests.filter(r => r.url === '/api/read').length, 1, 'a roadmap must not mark new replies as seen');
}
// The detail button must work even when the agent has an active assignment.
{
  const {phone, tap, doc, teamRequests} = makeEnv(false, true);
  await settle();
  const open = phone.openChat('A');
  teamRequests[0]('Working', {
    members: [{ name:'builder', status:'working' }],
    tasks: [
      { who:'builder', n:5, status:'todo', title:'Later' },
      { who:'builder', n:9, status:'inprogress', title:'Current task' },
    ],
  });
  await open;
  tap({ a:'agent', name:'builder' });
  const panel = doc.querySelector('#main').innerHTML;
  assert.ok(panel.includes('#9 Current task') && !panel.includes('#5 Later'), 'agent panel lost the current task');
}
// Hidden chats, internal notes and updates outside the visible thread are not read.
{
  const {phone, requests, doc, state, teamRequests} = makeEnv(false, true);
  const receipts = () => requests.filter(r => r.url === '/api/read').map(r => JSON.parse(r.opts.body));
  await settle();
  const thread = doc.querySelector('#thread');
  const opened = phone.openChat('A');
  doc.hidden = true;
  teamRequests[0]('Visible later');
  await opened;
  assert.deepEqual(receipts(), [], 'hidden page sent a receipt');
  doc.hidden = false;
  await phone.poll();
  assert.deepEqual(receipts(), [{team:'A', through:'Visible later'}]);
  await phone.poll();
  assert.equal(receipts().length, 1, 'same reply was acknowledged twice');
  Object.assign(thread, {scrollTop:0, scrollHeight:800, clientHeight:300});
  state.teams[0].unread = 1;
  const refresh = phone.pollTeam();
  teamRequests[1]('Do not clear');
  await refresh;
  await phone.poll();
  assert.equal(receipts().length, 1, 'scrolling through history cleared an unseen reply');
  thread.scrollTop = 500;
  await phone.poll();
  assert.equal(receipts().at(-1).through, 'Do not clear');
  const internal = phone.pollTeam();
  teamRequests[2]('Archived', {messages:[{ id:'secret', from:'lead', to:'coder', text:'Private', at:3 }]});
  await internal;
  await phone.poll();
  assert.equal(receipts().length, 2);
}
// A slow previous request must not paint or acknowledge another project's messages.
{
  const {phone, requests, doc, teamRequests} = makeEnv(false, true);
  await settle();
  const first = phone.openChat('A');
  const second = phone.openChat('B');
  assert.equal(teamRequests.length, 2);
  teamRequests[1]('Beta current');
  await second;
  await settle();
  teamRequests[0]('Alpha stale');
  await first;
  await settle();
  assert.equal(phone.teamId, 'B');
  const chat = doc.querySelector('#main').innerHTML;
  assert.ok(chat.includes('Beta current') && !chat.includes('Alpha stale'), 'late Alpha overwrote Beta');
  const acknowledgements = requests.filter(r => r.url === '/api/read').map(r => JSON.parse(r.opts.body).team);
  assert.deepEqual(acknowledgements, ['B'], 'read receipt for a chat that never loaded');
  assert.deepEqual(requests.filter(r => r.url === '/api/read').map(r => JSON.parse(r.opts.body)),
    [{team:'B', through:'Beta current'}], 'the server needs the last rendered id');
}
// Ignore out-of-order replies even for two refreshes of the same chat.
{
  const {phone, doc, teamRequests} = makeEnv(false, true);
  await settle();
  const opening = phone.openChat('A');
  const newer = phone.pollTeam();
  teamRequests[1]('New revision');
  await newer;
  teamRequests[0]('Old revision');
  await opening;
  await settle();
  const chat = doc.querySelector('#main').innerHTML;
  assert.ok(chat.includes('New revision') && !chat.includes('Old revision'), 'chat moved backwards');
}
// A failed write must never look sent just because a proxy returned HTTP 200.
for (const json of [async () => { throw new SyntaxError('HTML'); },
                    async () => ({ok:false}), async () => ({}), async () => null]) {
  const env = makeEnv();
  await settle();
  const {phone, doc} = env;
  await phone.openChat('jarvis');
  phone.drafts.jarvis = 'Keep draft';
  phone.attached.jarvis = [{name:'Note',path:'stored/note'}];
  env.replyOnce('/api/say', json);
  await phone.send('jarvis', 'Keep draft');
  assert.equal(phone.drafts.jarvis, 'Keep draft', 'unconfirmed send cleared a draft');
  assert.equal(phone.attached.jarvis[0].name, 'Note', 'unconfirmed send lost a file');
  assert.ok(doc.querySelector('#toast').className.includes('err'));
  assert.equal(env.requests.filter(x => x.url === '/api/say').length, 1, 'never retry a writing action');
  phone.select({id:'mine',from:'user',text:'My original'});
  phone.drafts.jarvis = 'My revision';
  env.replyOnce('/api/edit', json);
  await phone.send('jarvis', 'My revision');
  assert.equal(phone.drafts.jarvis, 'My revision', 'unconfirmed edit discarded changes');
  env.tap({a:'cancel-msg',box:'jarvis'});
  assert.equal(phone.drafts.jarvis, 'Keep draft');
  env.tap({a:'attach',box:'jarvis'});
  env.replyOnce('/api/upload?team=jarvis&name=bad.txt', json);
  await doc.querySelector('#filepick').onchange({target:{files:[{name:'bad.txt'}]}});
  assert.equal(phone.attached.jarvis.length, 1, 'invalid upload was attached');
  assert.ok(doc.querySelector('#toast').className.includes('err'));
}
// An upload must belong to this conversation and finish before a typed send.
// Two independent file pickers can resolve in either order on a slow link.
{
  const {phone, doc, tap, replyOnce, requests} = makeEnv();
  await settle();
  await phone.openChat('jarvis');
  phone.drafts.jarvis = 'Read both';
  const upload = (name, ack) => {
    tap({a:'attach', box:'jarvis'});
    replyOnce('/api/upload?team=jarvis&name='+name, ack);
    return doc.querySelector('#filepick').onchange({target:{files:[{name}]}});
  };
  let confirm;
  const first = upload('first.txt', () => new Promise(resolve => {confirm=resolve;}));
  await settle();
  await upload('second.txt', async () => ({ok:true,path:'b'}));
  await phone.send('jarvis', 'Read both');
  assert.equal(requests.filter(r=>r.url==='/api/say').length,0,'sent a partial message during upload');
  assert.equal(phone.drafts.jarvis,'Read both');
  await phone.openChat('A');
  await phone.send('A','Independent project');
  assert.equal(requests.filter(r=>r.url==='/api/say').length,1,'upload blocked an unrelated project');
  confirm({ok:true,path:'a'});
  await first;
  assert.equal(phone.attached.A?.length || 0,0,'an upload crossed conversations');
  await phone.openChat('jarvis');
  await phone.send('jarvis','Read both');
  const sent=requests.filter(r=>r.url==='/api/say').map(r=>JSON.parse(r.opts.body));
  assert.equal(sent.length,2);
  assert.deepEqual(sent[1].files.sort(),['a','b']);
  assert.equal(phone.attached.jarvis.length,0);
  await upload('oops.txt',async ()=>({ok:false}));
  await phone.send('jarvis','Try again after the error');
  assert.equal(requests.filter(r=>r.url==='/api/say').length,3,'failed upload left the composer locked');
}

// A slow save must not overwrite edits typed while waiting for Windows.
{
  const {phone, requests, replyOnce, doc} = makeEnv();
  await settle();
  await phone.openChat('jarvis');
  phone.drafts.jarvis = 'My original draft';
  phone.select({id:'m1',from:'user',text:'Original'});
  phone.drafts.jarvis = 'First correction';
  let confirm;
  replyOnce('/api/edit', () => new Promise(resolve => { confirm = resolve; }));
  const saving = phone.send('jarvis', 'First correction');
  await settle();
  phone.drafts.jarvis = 'Second correction';
  doc.querySelector('#in-jarvis').value = 'Second correction';
  confirm({ok:true});
  await saving;
  assert.equal(phone.drafts.jarvis, 'Second correction', 'typing disappeared while edit was saving');
  await phone.send('jarvis', 'Second correction');
  const sent = requests.filter(r => r.url === '/api/edit').map(r => JSON.parse(r.opts.body));
  assert.deepEqual(sent.map(r => [r.id, r.expected, r.text]),
    [['m1','Original','First correction'], ['m1','First correction','Second correction']]);
  assert.equal(phone.drafts.jarvis, 'My original draft');
  assert.equal(requests.filter(r => r.url === '/api/say').length, 0);
}
// A failed project refresh is independent of the dashboard, even if an old
// project request eventually succeeds. Keep the last confirmed chat intact.
{
  const {phone, doc, teamRequests, replyOnce} = makeEnv(false, true);
  await settle();
  const first = phone.openChat('A');
  teamRequests[0]('Confirmed');
  await first;
  const previous = phone.pollTeam();
  replyOnce('/api/team?id=A', async () => ({id:'A',messages:null}));
  await phone.pollTeam();
  await phone.poll();
  assert.ok(doc.querySelector('#main').innerHTML.includes('Confirmed'), 'failed project poll replaced good data');
  assert.equal(doc.querySelector('#dot').className, 'dot bad', 'dashboard hid the project outage');
  teamRequests[1]('Stale');
  await previous;
  assert.ok(!doc.querySelector('#main').innerHTML.includes('Stale'));
  const current = phone.pollTeam();
  teamRequests[2]('Recovered');
  await current;
  assert.ok(doc.querySelector('#main').innerHTML.includes('Recovered'));
  assert.equal(doc.querySelector('#dot').className, 'dot ok');
  replyOnce('/api/state', async () => ({}));
  await phone.poll();
  assert.equal(doc.querySelector('#dot').className, 'dot bad');
  const next = phone.pollTeam();
  teamRequests[3]('Project still available');
  await next;
  assert.ok(doc.querySelector('#main').innerHTML.includes('Project still available'));
  assert.equal(doc.querySelector('#dot').className, 'dot bad', 'a detail reply hid a dashboard outage');
  await phone.poll();
  assert.equal(doc.querySelector('#dot').className, 'dot ok');
}
// Stop is one request. The PC decides who is running, also agents that wait for an approval.
{
  const env = makeEnv();
  await settle();
  await env.phone.openChat('A');
  const toast = env.doc.querySelector('#toast');
  env.tap({a:'stop', team:'A'});
  await settle(8);
  const stops = env.requests.filter(r => r.url === '/api/stop-work').map(r => JSON.parse(r.opts.body));
  assert.deepEqual(stops, [{team:'A'}]);
  assert.equal(env.requests.filter(r => r.url === '/api/interrupt').length, 0);
  assert.equal(toast.textContent, 'Stoppad · 2', 'the page must say how many were stopped');
  env.replyOnce('/api/stop-work', async () => ({ok:true, message:'', stopped:0}));
  env.tap({a:'stop', team:'A'});
  await settle(8);
  assert.equal(toast.textContent, 'Inget körs just nu', 'nothing was stopped, so do not claim it');
}

// What was said stays on the page until the PC has accepted it.
{
  const env = await newConversation();
  const say = async () => { await startUtterance(env); await endUtterance(env); };
  const rows = () => env.doc.querySelector('#main').innerHTML.match(/data-a="voice-send"/g)?.length || 0;
  env.phone.drafts.A = 'Skrivet';
  await say();
  env.resolveVoice({error:'Upptaget'}, false, 503);
  await settle(8);
  assert.equal(env.sent.length, 0);
  assert.equal(env.phone.kept.get('A').length, 1, 'a failed transcription threw the recording away');
  assert.equal(rows(), 1, 'the recording needs a visible way to send it again');
  const id = env.phone.kept.get('A')[0].id;
  env.replyOnce('/api/say', async () => ({ok:false, error:'Databasen är upptagen'}));
  env.tap({a:'voice-send', box:'A', id});
  await settle();
  env.resolveVoice({text:'från rösten'});
  await settle(8);
  assert.equal(env.phone.kept.get('A')[0].text, 'från rösten', 'a failed send lost the words');
  env.tap({a:'voice-send', box:'A', id});
  await settle(8);
  assert.equal(env.voicePending.length, 0, 'words that are already written need no new transcription');
  assert.deepEqual(env.sent.map(m => m.body), [{text:'från rösten', team:'A', to:'lead'}]);
  const keys = env.requests.filter(r => r.url === '/api/say').map(r => r.opts.headers['Idempotency-Key']);
  assert.ok(keys[0] && keys[0] === keys[1], 'a retry must be recognised as the same message');
  assert.equal(env.phone.kept.size, 0);
  assert.equal(rows(), 0);
  assert.equal(env.phone.drafts.A, 'Skrivet');
  // Silence has nothing to keep.
  await say();
  env.resolveVoice({error:'Hörde inget'}, false, 422);
  await settle(8);
  assert.equal(env.phone.kept.size, 0);
  // Leaving the chat while the PC listens cancels the send, not the words.
  await say();
  await env.phone.openChat('B');
  env.resolveVoice({text:'kvar i A'});
  await settle(8);
  assert.equal(env.sent.length, 1);
  assert.equal(env.phone.kept.get('A')[0].text, 'kvar i A');
  env.tap({a:'voice-drop', box:'A', id:env.phone.kept.get('A')[0].id});
  assert.equal(env.phone.kept.size, 0);
  env.phone.stopConv();
}

// Replies are only read aloud when the owner has asked for it, or talks to Anton.
{
  const quiet = makeEnv(false, false, {});
  await settle();
  quiet.state.jarvis.push({id:'1', from:'Anton', text:'Tyst', at:5});
  await quiet.phone.poll();
  assert.equal(quiet.utterances.length, 0, 'the page spoke without being asked');

  const env = makeEnv(false, true, {});
  env.media.getUserMedia = async () => env.makeStream();
  await settle();
  const opened = env.phone.openChat('A');
  env.teamRequests[0]('Old');
  await opened;
  env.doc.querySelector('#conv').onclick();
  await settle();
  const next = env.phone.pollTeam();
  env.teamRequests[1]('Thread answer', {messages:[
    {id:'a', from:'lead', to:'user', text:'Old', at:1}, {id:'b', from:'lead', to:'user', text:'Thread answer', at:2},
    {id:'c', from:'lead', to:'coder', text:'Internal', at:3}]});
  await next;
  assert.deepEqual(env.utterances.map(u => u.text), ['Thread answer'], 'voice mode in a thread must read its replies');
  env.state.jarvis.push({id:'9', from:'Anton', text:'Main chat', at:9});
  await env.phone.poll();
  assert.equal(env.utterances.length, 1, 'voice mode belongs to the open thread');
  env.phone.stopConv();
  assert.equal(env.stored.speak, undefined, 'voice mode must not turn on reading aloud for good');
}

// An updated Anton serves a new page. Take it as soon as nothing here would be lost.
{
  const env = makeEnv();
  await settle();
  await env.phone.openChat('jarvis');
  env.state.page = 'new';
  env.phone.drafts.jarvis = 'Halvskrivet';
  await env.phone.poll();
  assert.equal(env.reloads.count, 0, 'a reload would delete the draft');
  env.phone.drafts.jarvis = '';
  await env.phone.poll();
  assert.equal(env.reloads.count, 0, 'do not throw the reader out of an open chat');
  env.emit('visibilitychange');
  await settle();
  assert.equal(env.reloads.count, 1);
  await env.phone.poll();
  assert.equal(env.reloads.count, 1, 'a page that does not change must not reload forever');
}
// Press-to-talk owns one pointer, one permission request and one destination.
function holdButton(env) {
  const button = el();
  button.dataset.box = env.phone.teamId || 'jarvis';
  env.phone.bindMic(button);
  const event = { pointerId: 7, preventDefault() {} };
  return { button, event };
}

async function testHoldMicrophone() {
  const failures = [];
  async function check(name, run) {
    try { await run(); }
    catch (error) { failures.push(name + ': ' + error.message); }
  }
  for (const end of ['release', 'cancel', 'navigate', 'hidden', 'pagehide', 'blur', 'lostpointercapture']) {
    await check('late permission after ' + end, async () => {
      const env = makeEnv();
      await env.phone.openChat('A');
      let grant;
      env.media.getUserMedia = () => new Promise(resolve => { grant = resolve; });
      const {button, event} = holdButton(env);
      const start = button.onpointerdown(event);
      if (end === 'release') await button.onpointerup(event);
      if (end === 'cancel') await button.onpointercancel(event);
      if (end === 'navigate') await env.phone.openChat('B');
      if (end === 'hidden') env.hide();
      if (end === 'pagehide') env.pagehide();
      if (end === 'blur' || end === 'lostpointercapture') env.emit(end, event);
      grant(env.makeStream());
      await start;
      assert.equal(env.tracks[0].stopped, true, 'microphone left open');
      assert.equal(env.proc, null);
      assert.equal(env.voicePending.length, 0);
    });
  }
  for (const end of ['cancel', 'leave', 'navigate', 'goal', 'graph', 'hidden', 'pagehide', 'blur', 'lostpointercapture', 'send', 'transcribing']) {
    await check('recording ' + end, async () => {
      const env = makeEnv();
      await env.phone.openChat('A');
      env.media.getUserMedia = async () => env.makeStream();
      const {button, event} = holdButton(env);
      await button.onpointerdown(event);
      assert.ok(env.phone.rec);
      env.phone.rec.t0 -= 750;
      feedChunk(env, .6, .1);
      if (end === 'cancel') button.onpointercancel(event);
      if (end === 'leave') button.onpointerleave(event);
      if (end === 'goal' || end === 'graph') env.tap({a:end});
      if (end === 'navigate') await env.phone.openChat('B');
      if (end === 'hidden') env.hide();
      if (end === 'pagehide') env.pagehide();
      if (end === 'blur' || end === 'lostpointercapture') {
        env.emit('lostpointercapture', {...event, pointerId: 9});
        assert.equal(env.tracks[0].stopped, false, 'another pointer cancelled the mic');
        env.emit(end, event);
      }
      if (end === 'send' || end === 'transcribing') {
        button.onpointerup({...event, pointerId:9});
        assert.equal(env.tracks[0].stopped, false, 'unrelated finger ended recording');
        const result = button.onpointerup(event);
        await settle();
        assert.equal(env.voicePending.length, 1);
        if (end === 'transcribing') await env.phone.openChat('B');
        env.resolveVoice({text:'message'});
        await result;
      }
      assert.equal(env.tracks[0].stopped, true, 'microphone left open');
      assert.equal(env.phone.rec, null);
      assert.equal(env.voicePending.length, 0);
      assert.equal(env.sent.length, end === 'send' ? 1 : 0);
      if (end === 'send') assert.equal(env.sent[0].body.team, 'A');
    });
  }
  // A tap keeps listening, the text follows the voice, and nothing is sent before the owner says so.
  async function tapped(env) {
    await env.phone.openChat('A');
    env.phone.drafts.A = 'Hej.';
    env.media.getUserMedia = async () => env.makeStream();
    const {button, event} = holdButton(env);
    await button.onpointerdown(event);
    await button.onpointerup(event);
    assert.ok(env.phone.rec?.tap, 'a tap did not keep listening');
    env.phone.rec.next = 0;
    feedChunk(env, .6, .1);
    await settle();
    return {button, event, field:env.doc.querySelector('#in-A')};
  }
  const asked = env => env.requests.filter(r => r.url.startsWith('/api/voice')).map(r => r.url.replace(/id=[0-9a-f]+/, 'id'));
  for (const end of ['tap', 'field', 'send', 'blur', 'old computer']) {
    await check('tapped recording ended by ' + end, async () => {
      const env = makeEnv();
      const {button, event, field} = await tapped(env);
      assert.deepEqual(asked(env), ['/api/voice/live?id&at=0']);
      if (end === 'old computer') env.resolveVoice({error:'unknown'}, false, 404);
      else {
        env.resolveVoice({text:'Kolla'});
        await settle();
        assert.equal(field.value, 'Hej. Kolla', 'the words did not follow the voice');
      }
      await settle();
      feedChunk(env, .6, .1);
      if (end === 'blur') {
        env.emit('blur');
        await settle();
        assert.equal(env.phone.drafts.A, 'Hej.', 'the words would show twice after another try');
        const [item] = env.phone.kept.get('A');
        assert.equal(item.blob.size, 44 + 2 * 19200, 'a part of the recording is missing');
        env.emit('focus');
        env.tap({a:'voice-send', box:'A', id:item.id});
        await settle();
        assert.equal(asked(env).at(-1), '/api/voice');
        env.resolveVoice({text:'Kolla bygget.'});
        await settle();
        assert.equal(env.phone.drafts.A, 'Hej. Kolla bygget.');
        assert.equal(env.phone.kept.size, 0);
        assert.equal(env.sent.length, 0);
        return;
      }
      const done = end === 'field' ? field.onclick() : end === 'send' ? env.tap({a:'send', box:'A'}) : button.onpointerdown(event);
      await settle();
      assert.equal(asked(env).at(-1), end === 'old computer' ? '/api/voice' : '/api/voice/live?id&at=9599&done=1');
      env.resolveVoice({text:'Kolla bygget.'});
      await done;
      await settle();
      assert.equal(env.tracks[0].stopped, true);
      if (end === 'send') assert.equal(env.sent[0].body.text, 'Hej. Kolla bygget.');
      else {
        assert.equal(env.phone.drafts.A, 'Hej. Kolla bygget.');
        assert.equal(env.sent.length, 0, 'sent before the owner had looked');
      }
    });
  }
  await check('a held recording goes out together with the draft', async () => {
    const env = makeEnv();
    await env.phone.openChat('A');
    env.phone.drafts.A = 'Hej.';
    env.media.getUserMedia = async () => env.makeStream();
    const {button, event} = holdButton(env);
    await button.onpointerdown(event);
    env.phone.rec.t0 -= 750;
    feedChunk(env, .6, .1);
    const done = button.onpointerup(event);
    await settle();
    env.resolveVoice({text:'Kolla bygget.'});
    await done;
    await settle();
    assert.equal(env.sent[0].body.text, 'Hej. Kolla bygget.');
  });
  for (const why of ['silence', 'length']) await check('a forgotten recording ends by itself after ' + why, async () => {
    const env = makeEnv();
    await tapped(env);
    env.resolveVoice({error:'offline'}, false, 503);
    await settle();
    let minutes = 0;
    for (; env.phone.rec && minutes < 20; minutes++) feedChunk(env, 60, why === 'length' ? .1 : 0);
    assert.equal(minutes, why === 'length' ? 10 : 2);
    await settle();
    assert.equal(env.tracks[0].stopped, true, 'microphone left open');
    const last = env.requests.filter(r => r.url === '/api/voice').at(-1);
    assert.ok(last.opts.body.size < 25 * 1024 * 1024, 'the PC would refuse the recording');
    env.resolveVoice({text:'Kolla bygget.'});
    await settle();
    assert.equal(env.phone.drafts.A, 'Hej. Kolla bygget.');
    assert.equal(env.sent.length, 0);
  });
  await check('sound is filtered before it is thinned out', async () => {
    const env = makeEnv();
    const loud = (hz, rate) => {
      const all = Float32Array.from({length:rate}, (_, i) => Math.sin(2 * Math.PI * hz * i / rate) / 2);
      const sound = new env.phone.Sound(rate);
      for (let i = 0; i < all.length; i += 4096) { sound.push(all.slice(i, i + 4096)); sound.take(false); }
      sound.take(true);
      const pcm = sound.parts.flatMap(p => [...p]);
      assert.ok(Math.abs(pcm.length - 16000) <= 1, 'samples were lost between the pieces: ' + pcm.length);
      const middle = pcm.slice(500, -500);
      return Math.sqrt(middle.reduce((a, v) => a + v * v, 0) / middle.length) / 0x7fff;
    };
    for (const rate of [44100, 48000]) {
      assert.ok(Math.abs(loud(1000, rate) - .3535) < .01, 'speech was changed');
      assert.ok(loud(11000, rate) < .005, 'a high tone was folded into the speech');
    }
  });
  for (const mode of ['press', 'conversation']) {
    await check('audio setup error in ' + mode, async () => {
      const env = makeEnv();
      await env.phone.openChat('A');
      env.media.getUserMedia = async () => env.makeStream();
      env.media.failSetup = true;
      if (mode === 'press') {
        const {button, event} = holdButton(env);
        await button.onpointerdown(event);
      } else {
        env.phone.convOn = true;
        await env.phone.startConv();
      }
      assert.equal(env.tracks[0].stopped, true, 'microphone left open on setup failure');
      assert.equal(env.phone.rec, null);
      assert.equal(env.phone.conv, null);
    });
  }
  for (const end of ['hidden', 'blur']) await check('page ' + end + ' in conversation', async () => {
    const env = await newConversation();
    if (end === 'hidden') env.hide(); else env.emit('blur');
    assert.equal(env.tracks[0].stopped, true, 'continuous mic left open');
    assert.equal(env.phone.convOn, false);
    assert.equal(env.phone.conv, null);
  });
  async function reply(env) {
    const at = env.state.jarvis.length + 1;
    env.state.jarvis.push({id:String(at), from:'Anton', text:'Test ' + at, at});
    await env.phone.poll();
  }
  const phase = env => env.doc.querySelector('#glod').dataset.phase;
  for (const event of ['hidden', 'pagehide', 'blur']) {
    await check('read aloud after ' + event, async () => {
      const env = makeEnv();
      await settle();
      await reply(env);
      assert.equal(phase(env), 'Talar');
      const old = env.utterances[0];
      if (event === 'hidden') env.hide(); else env.emit(event);
      assert.equal(env.speech.speaking, false, 'speech continued');
      old.onstart?.();
      assert.equal(phase(env), 'Redo', 'late speech event revived the speaking indicator');
      await reply(env);
      assert.equal(env.utterances.length, 1, 'a late poll spoke in the background');
      env.doc.hidden = false;
      env.emit(event === 'pagehide' ? 'pageshow' : event === 'blur' ? 'focus' : 'visibilitychange');
      await settle();
      await reply(env);
      assert.equal(env.utterances.length, 2, 'new replies should be audible after return');
      assert.equal(env.utterances[1].text, 'Test 3');
    });
  }
  await check('press interrupts read aloud before permission resolves', async () => {
    const env = makeEnv();
    await settle();
    await reply(env);
    const {button, event} = holdButton(env);
    let grant;
    env.media.getUserMedia = () => new Promise(resolve => { grant = resolve; });
    const start = button.onpointerdown(event);
    assert.equal(env.speech.speaking, false, 'phone kept speaking over the microphone');
    await reply(env);
    grant(env.makeStream());
    await start;
    await reply(env);
    assert.equal(env.utterances.length, 1, 'the phone read a reply into a recording');
    assert.equal(phase(env), 'Lyssnar');
    button.onpointercancel(event);
    assert.equal(phase(env), 'Redo');
    await reply(env);
    assert.equal(env.utterances.length, 2, 'cancelling must release read aloud');
  });
  await check('mute while hands-free is listening', async () => {
    const env = await newConversation();
    await env.phone.openChat('jarvis');
    await reply(env);
    env.doc.querySelector('#speak').onclick();
    assert.equal(env.speech.speaking, false, 'speaker off did not silence the current reply');
    assert.equal(phase(env), 'Lyssnar');
    await reply(env);
    assert.equal(env.utterances.length, 1, 'hands-free ignored the muted speaker');
    assert.ok(env.phone.conv);
    env.phone.stopConv();
  });
  await check('interrupt only the current reply', async () => {
    const env = await newConversation();
    await env.phone.openChat('jarvis');
    await reply(env);
    feedChunk(env, .24, .12);
    assert.ok(env.speech.speaking);
    env.speech.speaking = false;
    env.utterances[0].onend();
    await reply(env);
    feedChunk(env, .02, .12);
    assert.ok(env.speech.speaking, 'short bursts across separate replies were added together');
    feedChunk(env, .24, .12);
    assert.equal(env.speech.speaking, false);
    assert.equal(phase(env), 'Lyssnar', 'Glöd kept speaking after interruption');
    assert.equal(env.voicePending.length, 0);
    env.phone.stopConv();
  });
  await check('denied permission releases Glöd', async () => {
    const env = makeEnv();
    await settle();
    let pressed;
    env.doc.querySelector('#glod').setAttribute = (name, value) => {
      if (name === 'aria-pressed') pressed = String(value);
    };
    env.media.getUserMedia = async () => { throw new Error('test denial'); };
    env.doc.querySelector('#conv').onclick();
    await settle();
    assert.equal(env.phone.convOn, false);
    assert.equal(pressed, 'false', 'Glöd still advertised an active microphone');
  });
  assert.deepEqual(failures, []);
}
await testHoldMicrophone();

console.log('phone conversation and navigation checks passed');
