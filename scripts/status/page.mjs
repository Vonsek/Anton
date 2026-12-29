// @ts-check
import {current,desktopSteps,displayedStability,examples,goalCount,included,milliseconds,observedAge,report,reviewState,runState,selectChecks,subset,totals} from './status.mjs';
/** @typedef {import('./status.mjs').Report} Report */
/** @typedef {import('./status.mjs').Filter} Filter */
/** @typedef {import('./status.mjs').State} State */

/** @param {string} id */
function byId(id) {
  const node=document.getElementById(id);
  if (!node) throw Error('Saknar '+id);
  return node;
}
/** @template {keyof HTMLElementTagNameMap} T @param {T} tag @param {string} [value] @param {string} [type] */
function el(tag,value='',type='') {
  const node=document.createElement(tag);
  node.textContent=value;
  node.className=type;
  return node;
}
const fmt=new Intl.DateTimeFormat('sv-SE',{timeZone:'Europe/Stockholm',hour:'2-digit',minute:'2-digit'});
const day=new Intl.DateTimeFormat('sv-SE',{timeZone:'Europe/Stockholm',day:'numeric',month:'short'});
/** @param {string} at */
const stamp=at=>day.format(Date.parse(at))+' · '+fmt.format(Date.parse(at));
/** @type {State[]} */
const states=['pass','partial','fail','pending'];
const labels={all:'Alla',open:'Öppna',pass:'Godkända',partial:'Delvis',fail:'Fel',pending:'Återstår'};
const single={pass:'Godkänd',partial:'Delvis',fail:'Fel',pending:'Återstår'};
/** @type {Report|undefined} */
let data;
/** @type {Filter} */
let filter='all';
let checkView='';
let busy=false, offline=false, expanded=false;

function navigate() {
  const route=location.hash.slice(1);
  if(route==='content') return;
  const section=route.split('/')[0];
  const tab=['prov','plan','bilder'].includes(section)?section:'oversikt';
  byId('home').hidden=tab!=='oversikt';
  byId('tests').hidden=tab!=='prov';
  byId('goals').hidden=tab!=='plan';
  byId('examples').hidden=tab!=='bilder';
  const nextView=route==='prov/overlamning' || route==='prov/stabilitet'?route:'';
  if(checkView!==nextView) {
    checkView=nextView;
    filter='all';
    if(data) showChecks(data);
  }
  if(tab==='plan' && data) showPlan(data);
  for (const link of document.querySelectorAll('nav a')) {
    if(link.getAttribute('href')==='#'+tab) link.setAttribute('aria-current','page');
    else link.removeAttribute('aria-current');
  }
  const target=route==='oversikt/agenter' && data?.swarm ? 'swarm' :
    route==='oversikt/minne' && data?.meaning ? 'meaningEvidence' :
    route==='oversikt/nytt' && data?.digest ? 'digest' :
    route==='oversikt/app' && data?.desktop ? 'desktop' : null;
  if(target) {
    const box=byId(target);
    box.setAttribute('open','');
    box.scrollIntoView();
  } else window.scrollTo(0,0);
}

/** @param {number} count */
const agents=count=>count+(count===1?' agent':' agenter');
const verdicts={reading:'Pågående granskning',reported:'Granskning rapporterad',changes:'Ändringar behövs',
  verified:'Kontrollerad',declined:'Avvisad',waiting:'Ingen bedömning ännu'};

/** @param {string} id @param {string} at @param {number} now */
function observation(id,at,now) {
  const time=byId(id);
  time.textContent=stamp(at)+' · '+observedAge(at,now);
  time.setAttribute('datetime',at);
}

function showClock() {
  if(!data) return;
  const now=Date.now();
  const {work,peer,peerProblem,swarm,review}=data;
  if(swarm) {
    const recent=!offline && current({active:true,at:swarm.at},now);
    byId('swarmTitle').textContent=(recent?'Fördelning':'Tidigare fördelning')+' · '+agents(swarm.total);
    observation('swarmAt',swarm.at,now);
  }
  const running=!offline && current(work,now);
  byId('live').textContent=running?'Pågår nu':'Senaste arbete';
  byId('live').classList.toggle('on',running);
  observation('time',work.at,now);
  const busyPeer=!!peer && !offline && current(peer,now);
  byId('peerLive').textContent=peer?(busyPeer?'Pågår nu':'Senaste arbete'):(peerProblem?'Kan inte läsa':'Inväntar besked');
  byId('peerLive').classList.toggle('on',busyPeer);
  byId('peerTime').hidden=!peer;
  if(peer) observation('peerTime',peer.at,now);
  const result=review?reviewState(review,now,offline):'waiting';
  byId('verdict').textContent=verdicts[result];
  byId('verdict').dataset.result=result;
  byId('reviewTime').hidden=!review;
  if(review) observation('reviewTime',review.at,now);
  const last=peer && Date.parse(peer.at)>Date.parse(work.at)?peer.at:work.at;
  byId('stamp').textContent=offline?'Frånkopplad':running || busyPeer?'Aktuell':'Senast rapporterat';
  byId('update').textContent='Senast '+stamp(last)+' · Söker nytt var 12:e sekund';
  byId('stamp').title=stamp(last)+' svensk tid';
  if(data.run) {
    const labels={running:'Testkörning',waiting:'Väntar på nytt provbesked',ok:'Testkörning utan fel',failed:'Testkörning med fel'};
    byId('runTitle').textContent=labels[runState(data.run,now,offline)];
  }
}

/** @param {Report} snapshot */
function collaboration({peer,peerProblem,review}) {
  byId('peerTitle').textContent=peer?.title??'Ingen rapport';
  byId('peerWork').textContent=peer?.text??(peerProblem
    ? 'Rapporten behöver rättas. En ny kontroll görs vid nästa uppdatering.'
    : 'Här visas medarbetarens rapport när den kommer in.');
  byId('peerStep').hidden=!peer;
  byId('peerNext').textContent=peer?.next??'';
  byId('peerRef').textContent=peer?.ref.slice(0,8)??'';
  byId('verdictText').textContent=review?.detail??'';
}

/** @param {Report} snapshot */
function summary(snapshot) {
  const {work,checks,versions}=snapshot;
  byId('title').textContent=work.title;
  byId('work').textContent=work.text;
  byId('next').textContent=work.next;
  const count=totals(checks);
  byId('score').replaceChildren(el('strong',String(count.pass)),el('span',' av '+count.all+' kontroller godkända'));
  byId('segments').replaceChildren(...checks.map(c=>{
    const button=el('button','',c.state);
    button.title=c.name+' · '+single[c.state];
    button.setAttribute('aria-label',button.title);
    button.onclick=()=>{
      filter='all';
      if(data) showChecks(data);
      location.hash='prov';
      requestAnimationFrame(()=>{
        const row=byId('check-'+checks.indexOf(c));
        row.setAttribute('open','');
        row.querySelector('summary')?.focus({preventScroll:true});
        row.scrollIntoView({block:'center'});
      });
    };
    return button;
  }));
  byId('legend').replaceChildren(...states.map(state=>{
    const button=el('button','',state);
    button.append(el('i'),el('strong',String(count[state])),el('span',labels[state]));
    button.onclick=()=>{filter=state;if(data)showChecks(data);location.hash='prov'};
    return button;
  }));
  byId('versions').replaceChildren(...versions.map(v=>{
    const item=el('div'), label=el('h3',v.name);
    label.append(el('code',v.ref));
    item.append(label,el('p',v.detail));
    return item;
  }));
}

/** @param {Report} snapshot */
function timeline(snapshot) {
  byId('history').replaceChildren(...snapshot.history.slice(0,expanded?undefined:5).map(event=>{
    const row=el('li'), time=el('time',stamp(event.at));
    time.dateTime=event.at;
    row.append(time,el('p',event.text));
    return row;
  }));
  byId('more').hidden=snapshot.history.length<=5;
  byId('more').textContent=expanded?'Visa färre':'Visa alla händelser';
  byId('more').setAttribute('aria-expanded',String(expanded));
}

/** @param {string} ref @param {string} target */
function versionLabel(ref,target) {
  const short=ref.slice(0,8);
  return ref!==target && target.startsWith(short)?ref:short;
}

/** @param {Report} snapshot */
function showChecks(snapshot) {
  const view=checkView==='prov/overlamning'?snapshot.handover:null;
  const score=displayedStability(snapshot);
  const stabilityView=checkView==='prov/stabilitet';
  const stability=stabilityView?score:null;
  const checks=stability?.items??snapshot.checks;
  const link=byId('stabilityLink');
  link.hidden=!score;
  byId('stability').hidden=!stability;
  if(score) {
    const result=score.pass+' av '+score.total+' godkända ('+score.percent+' %)';
    const installed=snapshot.desktop?.installed;
    const difference=installed && installed!==score.ref?' · Installerad version '+versionLabel(installed,score.ref):'';
    const target='Målversion '+score.ref.slice(0,8);
    link.textContent='Stabilitetskrav · '+result+' · '+target+' ↗';
    byId('stabilityResult').textContent=result+' · '+target+difference;
  }
  byId('takeoverLink').hidden=!snapshot.handover;
  byId('checkTitle').textContent=stabilityView?'Stabilitetskrav':view?'Kan Anton ta över?':'Kontroller';
  byId('checksIntro').hidden=!!view || stabilityView;
  byId('assessment').hidden=!view;
  byId('allChecks').hidden=!view && !stabilityView;
  const filters=byId('filters');
  filters.hidden=stabilityView && !score;
  if(filters.hidden) {
    byId('checks').replaceChildren(el('p','Underlag saknas för stabilitetskraven.'));
    return;
  }
  if(view) {
    byId('judgement').textContent=view.text;
    byId('proposal').textContent=view.next;
    byId('assessed').textContent=stamp(view.at);
    byId('assessed').setAttribute('datetime',view.at);
  }
  const selected=selectChecks(checks,filter,view?.names);
  /** @type {Filter[]} */
  const choices=['all','open',...states];
  if (!filters.childElementCount) {
    for (const key of choices) {
      const button=el('button');
      button.onclick=()=>{filter=key;if(data)showChecks(data)};
      filters.append(button);
    }
  }
  choices.forEach((key,i)=>{
    const button=filters.children[i];
    button.textContent=labels[key]+' '+selectChecks(checks,key,view?.names).length;
    button.setAttribute('aria-pressed',String(filter===key));
  });
  const groups=new Set(selected.map(c=>c.group));
  const result=byId('checks');
  if (!groups.size) {result.replaceChildren(el('p','Inga kontroller i detta läge.'));return}
  result.replaceChildren(...Array.from(groups,group=>{
    const block=el('section');
    block.append(el('h2',group));
    for (const c of selected.filter(item=>item.group===group)) {
      const row=el('details'), label=el('summary');
      row.id='check-'+checks.indexOf(c);
      const proof=stability?.items.find(item=>item.name===c.name);
      const name=el('span',c.name);
      if(proof) name.append(el('small',proof.label));
      label.append(name,el('strong',proof?.previous?'Prova igen':single[c.state],c.state));
      row.append(label);
      if(stability && proof?.at) {
        const time=el('time',stamp(proof.at)),evidence=el('p');
        time.dateTime=proof.at;
        const outcome=proof.previous?'Annan version · '+single[proof.previous]+' · ':'';
        evidence.append(outcome,el('code',versionLabel(proof.ref,stability.ref)),' · ',time);
        row.append(evidence);
      }
      row.append(el('p',c.detail));
      block.append(row);
    }
    return block;
  }));
}

/** @param {ReturnType<typeof subset>[number]} item */
function itemRow(item) {
  const li=el('li'), card=el('details'), title=el('summary');
  title.append(el('code',item.id),el('span',item.name));
  if(item.install!=='Group') {
    const local=item.install==='Local';
    title.append(el('small',local?'Windows':'Övrigt',local?'included':''));
  }
  const open=el('p',item.next);
  open.prepend(el('strong',item.install==='Group'?'Återstod  ':'Att följa upp  '));
  card.append(title,el('p',item.note),open);
  li.append(card);
  return li;
}

/** @param {Report} snapshot */
function showPlan(snapshot) {
  const past=snapshot.past;
  const search=byId('find');
  if(!past || !(search instanceof HTMLInputElement)){
    byId('register').hidden=true;
    byId('goalTotal').textContent=goalCount(snapshot.plan)+' mål. Sammanställningen behöver uppdateras.';
    byId('planList').replaceChildren();
    return;
  }
  byId('register').hidden=false;
  const sheet=location.hash==='#plan/punkter'?'board':location.hash==='#plan/omraden'?'stages':'goals';
  if(search.dataset.sheet!==sheet) search.value='';
  search.dataset.sheet=sheet;
  byId('goalsLink').textContent=past.goals.length+' mål';
  byId('boardLink').textContent=past.board.length+' punkter';
  byId('stagesLink').textContent=past.stages.length+' områden';
  for(const link of document.querySelectorAll('#planModes a')) {
    if(link.id===sheet+'Link') link.setAttribute('aria-current','page');
    else link.removeAttribute('aria-current');
  }
  const all=past[sheet], items=subset(all,search.value);
  const caption=sheet==='stages'?'Arbetsområdena kopplar ihop målen med punkterna i överlämningen. Samma punkt kan höra till flera områden.':
    included(all)+' av '+all.length+' hade stöd i Windows-versionen den 22 december. Övrigt omfattar bland annat utredningar och prototyper.';
  byId('goalTotal').textContent=caption;
  byId('historical').textContent='Historiskt underlag från 22 december 2026. Märkningen Windows säger att det fanns kod i den versionen. För dagens provresultat, öppna Kontroller.';
  const list=byId('planList');
  if(!items.length){list.replaceChildren(el('p','Inga träffar.'));return}
  const categories=new Set(items.map(item=>item.group));
  list.replaceChildren(...Array.from(categories,group=>{
    const entries=items.filter(item=>item.group===group);
    const rows=el('ul');
    rows.append(...entries.map(itemRow));
    if(sheet!=='goals') return rows;
    const box=el('details'), title=el('summary');
    title.append(el('span',group),el('small',entries.length+' mål'));
    box.open=!!search.value.trim();
    box.append(title,rows);
    return box;
  }));
}

/** @param {Report} next */
function gallery(next) {
  const choices=examples.filter(e=>next.images.includes(e.file));
  const options=byId('options');
  const first=choices[0];
  byId('exampleLink').hidden=!first;
  if(!first){
    if(location.hash==='#bilder') location.hash='oversikt';
    return;
  }
  /** @param {typeof first} item */
  function choose(item) {
    byId('caption').textContent=item.note;
    byId('image').setAttribute('alt',item.name+' · '+item.note);
    byId('image').setAttribute('src',item.file);
    byId('original').setAttribute('href',item.file);
    for (const button of options.children) button.setAttribute('aria-pressed',String(button.textContent===item.name));
  }
  options.replaceChildren(...choices.map(item=>{
    const button=el('button',item.name);
    button.onclick=()=>choose(item);
    return button;
  }));
  choose(first);
}

/** @param {Report} next */
function runProgress(next) {
  const run=next.run;
  byId('run').hidden=!run;
  if(!run) return;
  const fmtCount=new Intl.NumberFormat('sv-SE');
  byId('runTotal').textContent=fmtCount.format(run.counted)+' av '+fmtCount.format(run.total)+' rapporterade';
  byId('runBar').setAttribute('max',String(run.total));
  byId('runBar').setAttribute('value',String(run.counted));
  byId('runResults').replaceChildren(
    el('span',fmtCount.format(run.passed)+' godkända','pass'),
    el('span',fmtCount.format(run.failed)+' fel',run.failed?'fail':''),
    el('span',fmtCount.format(run.ignored)+' överhoppade')
  );
  if(run.ref) byId('runResults').append(el('code',run.ref.slice(0,8)));
  if(run.at) {
    const time=el('time','Senaste besked '+stamp(run.at));
    time.dateTime=run.at;
    byId('runResults').append(time);
  }
}

/** @param {Report['meaning']} outcome */
function meaningEvidence(outcome) {
  const box=byId('meaningEvidence'),tables=byId('meaningTables');
  box.hidden=!outcome;
  tables.replaceChildren();
  if(!outcome) {
    box.removeAttribute('open');
    return;
  }
  byId('meaningAt').textContent=stamp(outcome.at);
  byId('meaningAt').setAttribute('datetime',outcome.at);
  /** @param {string} title @param {typeof outcome.test} pair @param {boolean} [times] */
  const table=(title,pair,times=false)=>{
    const grid=el('table'),head=grid.createTHead().insertRow(),body=grid.createTBody();
    grid.createCaption().textContent=title;
    for (const [label,ref] of [['Sökning',''],['Ord',outcome.base],['Med AI',outcome.ref]]) {
      const th=el('th',label);
      th.scope='col';
      if(ref) th.append(el('code',ref.slice(0,8)));
      head.append(th);
    }
    /** @param {string} label @param {(m:typeof pair.before)=>string} value */
    const row=(label,value)=>{
      const tr=body.insertRow(),th=el('th',label);
      th.scope='row';
      tr.append(th,el('td',value(pair.before)),el('td',value(pair.after)));
    };
    if(times) {
      row('Första frågan',m=>milliseconds(m.firstUs));
      row('Övriga, median',m=>milliseconds(m.medianUs));
      row('Övriga, längst',m=>milliseconds(m.maxUs));
    } else {
      row('Hittade svar',m=>m.hits+' / '+pair.size);
      row('Extra utdrag',m=>String(m.extra));
      row('Avstod på orelaterade',m=>m.quiet+' / '+pair.negatives);
    }
    tables.append(grid);
  };
  table('Kontrollprov',outcome.test);
  table('Underlag för modellval',outcome.study);
  table('Söktid i kontrollprovet',outcome.test,true);
}

/** @param {Report['comparison']} study */
function memoryEvidence(study) {
  const box=byId('memoryEvidence'),list=byId('comparisons');
  box.hidden=!study;
  list.replaceChildren();
  if(!study) {
    box.removeAttribute('open');
    return;
  }
  byId('measuredAt').textContent=stamp(study.at);
  byId('measuredAt').setAttribute('datetime',study.at);
  /** @param {string} name @param {typeof study.later} pair */
  const group=(name,pair)=>{
    const table=el('table'),head=table.createTHead().insertRow(),body=table.createTBody();
    table.createCaption().textContent=name+' · '+pair.questions+' frågor';
    const first=el('th','Version');
    first.scope='col';
    head.append(first);
    for (const [label,ref] of [['Före',study.base],['Efter',study.ref]]) {
      const th=el('th',label);
      th.scope='col';
      th.append(el('code',ref.slice(0,8)));
      head.append(th);
    }
    /** @param {string} label @param {(m:typeof pair.before)=>string|number} format */
    const row=(label,format)=>{
      const tr=body.insertRow(),title=el('th',label);
      title.scope='row';
      tr.append(title,el('td',String(format(pair.before))),el('td',String(format(pair.after))));
    };
    row('Hittade fakta',m=>m.hits+' / '+pair.facts);
    row('Relevanta utdrag',m=>m.shown?m.correct+' / '+m.shown:'Inga');
    row('Missade ändringar',m=>m.missed);
    row('Fel ämne',m=>m.subject);
    row('Fel projekt',m=>m.workspace);
    row('Förbjudna källor',m=>m.forbidden);
    const changes=el('dl');
    changes.append(el('dt','Nya träffar'),el('dd',String(pair.gained),pair.gained?'more':''),
      el('dt','Förlorade träffar'),el('dd',String(pair.lost),pair.lost?'less':''));
    const result=el('div');
    result.append(table,changes);
    list.append(result);
  };
  group('Senare beslut',study.later);
  group('Nära i tid',study.near);
  group('Korta samtal',study.short);
}

/** @param {Report} next */
function latest(next) {
  const {digest}=next;
  byId('digest').hidden=!digest;
  if(!digest) {
    byId('updates').replaceChildren();
    byId('digestNote').textContent='';
    return;
  }
  const when=byId('digestAt');
  when.setAttribute('datetime',digest.at);
  when.textContent=stamp(digest.at);
  byId('digestNote').textContent=digest.note;
  byId('updates').replaceChildren(...digest.items.map(item=>{
    const row=el('li'), heading=el('h3');
    const available=(item.section!=='bilder' || next.images.length>0) && (item.section!=='oversikt/minne' || next.meaning);
    if(available) {
      const link=el('a',item.name);
      link.href='#'+item.section;
      const arrow=el('b','↗');
      arrow.setAttribute('aria-hidden','true');
      link.append(arrow);
      heading.append(link);
    } else heading.textContent=item.name;
    row.append(heading,el('p',item.detail));
    return row;
  }));
}

/** @param {Report['swarm']} swarm */
function showSwarm(swarm) {
  const box=byId('swarm'),list=byId('areas');
  box.hidden=!swarm;
  if(!swarm) {
    box.removeAttribute('open');
    list.replaceChildren();
    return;
  }
  list.replaceChildren(...swarm.areas.map(area=>{
    const row=el('li');
    row.append(el('h3',area.name),el('strong',agents(area.count)),el('p',area.work));
    return row;
  }));
}

/** @param {Report['desktop']} desktop */
function showDesktop(desktop) {
  byId('desktop').hidden=!desktop;
  const steps=byId('desktopSteps');
  steps.replaceChildren();
  byId('installedRef').textContent=desktop?.installed.slice(0,8)??'';
  byId('desktopNote').textContent='';
  if(!desktop) return;
  const from=desktop.previous.slice(0,8),to=desktop.candidate.slice(0,8);
  byId('desktopNote').textContent=desktop.installed===desktop.candidate
    ? 'Du har '+to+' installerad. Föregående version '+from+' finns i säkerhetskopian.'
    : 'Du har '+from+' installerad. Jag förbereder '+to+' på samma dator.';
  desktopSteps.forEach(({name},index)=>{
    const evidence=desktop.events[index];
    const item=el('li','',evidence?'observed':'');
    const line=el('div');
    line.append(el('h3',name));
    if(evidence) {
      const time=el('time',stamp(evidence.at));
      time.dateTime=evidence.at;
      line.append(time);
      item.append(line,el('p',evidence.note));
    } else {
      line.append(el('span',index===desktop.events.length?'Nästa steg':'Återstår'));
      item.append(line);
    }
    steps.append(item);
  });
}

/** @param {Report} next */
function render(next) {
  const prev=data;
  data=next;
  byId('content').hidden=false;
  if(!prev || JSON.stringify([prev.peer,prev.peerProblem,prev.review])!==JSON.stringify([next.peer,next.peerProblem,next.review])) {
    collaboration(next);
  }
  if(JSON.stringify(prev?.run)!==JSON.stringify(next.run)) runProgress(next);
  if(JSON.stringify(prev?.swarm)!==JSON.stringify(next.swarm)) showSwarm(next.swarm);
  if(JSON.stringify(prev?.desktop)!==JSON.stringify(next.desktop)) showDesktop(next.desktop);
  if(JSON.stringify(prev?.digest)!==JSON.stringify(next.digest) || !!next.meaning!==!!prev?.meaning ||
     JSON.stringify(prev?.images)!==JSON.stringify(next.images)) latest(next);
  if(JSON.stringify(prev?.comparison)!==JSON.stringify(next.comparison)) memoryEvidence(next.comparison);
  if(JSON.stringify(prev?.meaning)!==JSON.stringify(next.meaning)) meaningEvidence(next.meaning);
  const changed=JSON.stringify(prev?.checks)!==JSON.stringify(next.checks);
  if (changed || JSON.stringify(prev?.versions)!==JSON.stringify(next.versions)) summary(next);
  else {
    byId('title').textContent=next.work.title;
    byId('work').textContent=next.work.text;
    byId('next').textContent=next.work.next;
  }
  if(changed || JSON.stringify(prev?.handover)!==JSON.stringify(next.handover) ||
     JSON.stringify(prev?.stability)!==JSON.stringify(next.stability) || prev?.desktop?.installed!==next.desktop?.installed ||
     prev?.desktop?.previous!==next.desktop?.previous) {
    const open=new Set(Array.from(document.querySelectorAll('#checks details[open] summary span'),n=>n.textContent));
    showChecks(next);
    for(const row of document.querySelectorAll('#checks details')) {
      if(open.has(row.querySelector('summary span')?.textContent??'')) row.setAttribute('open','');
    }
  }
  if(JSON.stringify(prev?.history)!==JSON.stringify(next.history)) timeline(next);
  if(JSON.stringify(prev?.past)!==JSON.stringify(next.past) || !prev) showPlan(next);
  if(JSON.stringify(prev?.images)!==JSON.stringify(next.images)) gallery(next);
  if((next.meaning && !prev?.meaning && location.hash==='#oversikt/minne') ||
    (next.swarm && !prev?.swarm && location.hash==='#oversikt/agenter') ||
    (next.desktop && !prev?.desktop && location.hash==='#oversikt/app') ||
    (next.digest && !prev?.digest && location.hash==='#oversikt/nytt')) navigate();
}

async function refresh() {
  if(busy) return;
  busy=true;
  const abort=new AbortController();
  const timer=setTimeout(()=>abort.abort(),8000);
  byId('refresh').setAttribute('aria-busy','true');
  try {
    const response=await fetch('report.json',{cache:'no-store',signal:abort.signal});
    if(!response.ok) throw Error('HTTP '+response.status);
    const next=report(await response.json());
    render(next);
    offline=false;
    byId('error').hidden=true;
  } catch(error) {
    offline=true;
    byId('error').textContent='Kunde inte hämta rapporten. '+(data?'Senast hämtade uppgifter visas. ':'')+
      'Kontrollera anslutningen eller försök uppdatera igen.';
    byId('error').hidden=false;
    if(!data) byId('stamp').textContent='Frånkopplad';
    console.warn('Status saknas',error);
  } finally {
    clearTimeout(timer);
    busy=false;
    byId('refresh').setAttribute('aria-busy','false');
    showClock();
  }
}
byId('more').onclick=()=>{expanded=!expanded;if(data)timeline(data)};
byId('refresh').onclick=refresh;
byId('find').oninput=()=>{if(data)showPlan(data)};
window.addEventListener('hashchange',navigate);
document.addEventListener('visibilitychange',()=>{if(!document.hidden){showClock();refresh()}});
setInterval(()=>{if(!document.hidden){showClock();refresh()}},12000);
navigate();
refresh();
