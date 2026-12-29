// @ts-check
/** @typedef {{total:number,passed:number,failed:number,ignored:number,state:'running'|'failed'|'ok',at?:string,ref?:string}} Run */

/** @param {unknown} value @returns {value is number} */
function number(value) {
  return typeof value==='number' && Number.isSafeInteger(value) && value>=0;
}

/** @param {unknown} input @returns {(Run & {counted:number})|null} */
export function progress(input) {
  if(!input || typeof input!=='object' || !('total' in input) || !('passed' in input) ||
    !('failed' in input) || !('ignored' in input) || !('state' in input)) return null;
  const {total,passed,failed,ignored,state}=input;
  if(!number(total) || !total || !number(passed) || !number(failed) || !number(ignored)) return null;
  if(state!=='running' && state!=='failed' && state!=='ok') return null;
  const counted=passed+failed+ignored;
  if(counted>total || (state==='ok' && (counted!==total || failed))) return null;
  const at='at' in input && typeof input.at==='string' && Number.isFinite(Date.parse(input.at)) &&
    /Z$/.test(input.at) ? input.at : undefined;
  const ref='ref' in input && typeof input.ref==='string' && /^[a-f0-9]{40}$/.test(input.ref) ? input.ref : undefined;
  return {total,passed,failed,ignored,counted,state,at,ref};
}

/** A stalled job may still be alive. Only the runner can give a final verdict.
 * @param {Run} run @param {number} now @param {boolean} offline */
export function runState(run,now,offline) {
  if(run.state!=='running') return run.state;
  return !offline && run.at && current({active:true,at:run.at},now) ? 'running' : 'waiting';
}
/** @typedef {'pass'|'partial'|'fail'|'pending'} State */
/** @typedef {{group:string,name:string,state:State,detail:string}} Check */
/** @typedef {'all'|'open'|State} Filter */
/** @typedef {ReturnType<typeof report>} Report */

// Only reviewed UI fixtures placed in the export may appear here.
export const examples=[
  {file:'111-minneskarta-mork.png',name:'Mörkt läge',note:'Välj en nod för att läsa minnet och öppna meddelandet det kommer från.'},
  {file:'mobile-webkit-sv.png',name:'Mobilwebb',note:'Runda noder visar meddelanden. Gröna diamanter anger hur många minnen som hör till varje källa. Provat i WebKit med simulerad mobilskärm.'},
  {file:'114-minneskarta-bredvid.png',name:'Bredvid chatten',note:'Kartan kan stå öppen medan du skriver i ett brett fönster.'},
  {file:'116-minneskarta-nytt.png',name:'Nytt minne',note:'En ny uppgift om sista båten visas med källa och relaterade ord.'},
  {file:'115-minneskarta-kopplingar.png',name:'Kopplingar',note:'Heldragna linjer visar sparade samband. Streckade linjer visar förslag utifrån gemensamma ord.'},
  {file:'112-minneskarta-ljus.png',name:'Ljust läge',note:'Tidsreglaget låter dig följa hur de synliga minnena kom till.'},
  {file:'113-minneskarta-liten.png',name:'Litet fönster',note:'Vid mindre utrymme döljs några etiketter så att noderna förblir klickbara.'}
];

/** @param {unknown} value @param {string} key @returns {unknown} */
function field(value,key) {
  if (!value || typeof value!=='object' || !Object.hasOwn(value,key)) throw Error('Saknar fältet '+key);
  return Reflect.get(value,key);
}

/** @param {unknown} value @param {string} key */
function text(value,key) {
  const part=field(value,key);
  if (typeof part!=='string' || !part.trim() || part.length>600 ||
      /[\\\r\n]|[a-z]:\/|(?:^| )\/(?:home|Users|mnt)\/|https?:|bearer\s|-----BEGIN /i.test(part)) {
    throw Error('Kontrollera texten i '+key);
  }
  return part.trim();
}

/** @param {unknown} value */
function date(value) {
  const at=text(value,'at');
  if (!Number.isFinite(Date.parse(at)) || !/(Z|[+-]\d\d:\d\d)$/.test(at)) throw Error('Ogiltig tidsstämpel');
  return at;
}

/** @param {unknown} value @param {string} key @returns {unknown[]} */
function list(value,key) {
  const parts=field(value,key);
  if (!Array.isArray(parts) || !parts.length) throw Error('Tom lista i '+key);
  return parts;
}

/** @param {unknown} value @returns {Check} */
function check(value) {
  const state=text(value,'state');
  if (state!=='pass' && state!=='fail' && state!=='partial' && state!=='pending') throw Error('Okänt provläge');
  return {name:text(value,'name'),group:text(value,'group'),state,detail:text(value,'detail')};
}

/** @param {unknown} row */
function evidence(row) {
  const install=text(row,'install');
  if(!['Local','None','Group'].includes(install)) throw Error('Kontrollera versionsuppgiften');
  return {id:text(row,'id'),name:text(row,'name'),group:text(row,'group'),note:text(row,'note'),next:text(row,'next'),install};
}

/** @param {unknown} notes */
export function pastRows(notes) {
  return {goals:list(notes,'goals').map(evidence),board:list(notes,'board').map(evidence),stages:list(notes,'stages').map(evidence)};
}

/** @param {ReturnType<typeof evidence>[]} rows @param {string} query */
export function subset(rows,query) {
  const term=query.trim().toLocaleLowerCase('sv-SE');
  if(/^(#|g|s)\d+$/.test(term)) return rows.filter(item=>item.id.toLowerCase()===term);
  return rows.filter(item=>[item.name,item.group,item.id,item.note,item.next].join(' ').toLocaleLowerCase('sv-SE').includes(term));
}

/** @param {ReturnType<typeof evidence>[]} rows */
export function included(rows) {
  return rows.filter(item=>item.install==='Local').length;
}

/** @param {unknown} w */
function activity(w) {
  const active=field(w,'active');
  if (typeof active!=='boolean') throw Error('Saknar aktivt läge');
  return {active,at:date(w),title:text(w,'title'),text:text(w,'text'),next:text(w,'next')};
}

/** @param {unknown} record */
function revision(record) {
  const ref=text(record,'ref');
  if(!/^[a-f0-9]{40}$/.test(ref)) throw Error('Ange hela versionsnumret');
  return ref;
}

/** Only explicit counts can cross from the test receipts into the shared view.
 * @param {unknown} row @param {string} key */
function count(row,key) {
  const value=field(row,key);
  if(!number(value)) throw Error('Ogiltigt antal för '+key);
  return value;
}

/** A dated allocation includes agents waiting for tests or a new task.
 * @param {unknown} value */
function swarmOf(value) {
  if(!value || typeof value!=='object' || !('swarm' in value) || value.swarm==null) return null;
  const areas=list(value.swarm,'areas').map(row=>({
    name:text(row,'name'),count:count(row,'count'),work:text(row,'work')
  }));
  const names=new Set(areas.map(area=>area.name.toLocaleLowerCase('sv-SE')));
  if(names.size!==areas.length) throw Error('Dubblett bland agenternas områden');
  const total=areas.reduce((sum,area)=>sum+area.count,0);
  if(!number(total)) throw Error('Ogiltigt antal agenter');
  return {at:date(value.swarm),areas,total};
}

/** @param {unknown} row @param {number} facts */
function measurement(row,facts) {
  const hits=count(row,'hits'),correct=count(row,'correct'),shown=count(row,'shown'),missed=count(row,'missed');
  if(hits>facts || correct>shown || missed>facts-hits) throw Error('Orimligt provresultat');
  return {hits,correct,shown,missed,subject:count(row,'subject'),workspace:count(row,'workspace'),forbidden:count(row,'forbidden')};
}

/** @param {unknown} row */
function pairedResults(row) {
  const questions=count(row,'questions'),facts=count(row,'facts'),gained=count(row,'gained'),lost=count(row,'lost');
  const before=measurement(field(row,'before'),facts),after=measurement(field(row,'after'),facts);
  if(!questions || !facts || lost>before.hits || gained>facts-before.hits || before.hits-lost+gained!==after.hits)
    throw Error('Förändringen stämmer inte med antalet träffar');
  return {questions,facts,before,after,gained,lost};
}

/** @param {unknown} value */
export function comparison(value) {
  const ref=revision(value),base=revision({ref:field(value,'base')});
  if(ref===base) throw Error('Två olika versioner krävs för en jämförelse');
  return {ref,base,at:date(value),later:pairedResults(field(value,'later')),
    near:pairedResults(field(value,'near')),short:pairedResults(field(value,'short'))};
}

/** @param {unknown} value @param {number} size @param {number} negatives */
function answers(value,size,negatives) {
  const hits=count(value,'hits'),quiet=count(value,'quiet'),extra=count(value,'extra');
  const firstUs=count(value,'firstUs'),medianUs=count(value,'medianUs'),maxUs=count(value,'maxUs');
  if(hits>size || quiet>negatives || extra<negatives-quiet || maxUs<medianUs ||
    !firstUs || !medianUs) throw Error('Orimligt utfall för omformuleringar');
  return {hits,quiet,extra,firstUs,medianUs,maxUs};
}

const msFormat=new Intl.NumberFormat('sv-SE',{maximumFractionDigits:3});
/** @param {number} microseconds */
export function milliseconds(microseconds) {
  return msFormat.format(microseconds/1000)+' ms';
}

/** Counts are for the fixed 32 + 12 question set only. @param {unknown} value */
export function meaningResults(value) {
  /** @param {string} group @param {number} size @param {number} negatives */
  function pair(group,size,negatives) {
    const row=field(value,group);
    return {size,negatives,before:answers(field(row,'before'),size,negatives),
      after:answers(field(row,'after'),size,negatives)};
  }
  return {ref:revision(value),base:revision({ref:field(value,'base')}),at:date(value),
    study:pair('study',8,4),test:pair('test',24,8)};
}

/** Only this small update is supplied by the second writer. @param {unknown} record */
export function partner(record) {
  const update=activity(record);
  if(update.title.length>48 || update.text.length>220 || update.next.length>140) throw Error('För lång status');
  return {...update,ref:revision(record)};
}

/** Only the main report supplies review decisions. @param {unknown} source
 * @returns {{at:string,ref:string,state:'reading'|'changes'|'verified'|'declined',detail:string}|null} */
export function decision(source) {
  if(!source || typeof source!=='object' || !('review' in source) || source.review==null) return null;
  const review=source.review;
  const state=text(review,'state');
  if(state!=='reading' && state!=='changes' && state!=='verified' && state!=='declined') throw Error('Okänd bedömning');
  return {at:date(review),ref:revision(review),state,detail:text(review,'detail')};
}

/** @param {unknown} value */
function digestItem(value) {
  const section=text(value,'section');
  if(section!=='bilder' && section!=='oversikt/minne' && section!=='prov' && section!=='plan') {
    throw Error('Okänd sida för dagens ändring');
  }
  return {name:text(value,'name'),detail:text(value,'detail'),section};
}

/** @param {unknown} value */
function digestOf(value) {
  if(!value || typeof value!=='object' || !('digest' in value) || value.digest==null) return null;
  const items=list(value.digest,'items').map(digestItem);
  if(new Set(items.map(item=>item.name)).size!==items.length) throw Error('Dubblett bland dagens ändringar');
  return {at:date(value.digest),note:text(value.digest,'note'),items};
}

/** A handover assessment references the same checks as the main view.
 * @param {unknown} value @param {Check[]} checks */
function handoverOf(value,checks) {
  if(!value || typeof value!=='object' || !('handover' in value) || value.handover==null) return null;
  const record=value.handover;
  const names=list(record,'names').map(name=>text({name},'name'));
  if(new Set(names).size!==names.length || names.some(name=>checks.filter(c=>c.name===name).length!==1)) {
    throw Error('Varje prov i bedömningen måste hänvisa till en unik kontroll');
  }
  return {at:date(record),text:text(record,'text'),next:text(record,'next'),names};
}

/** Only evidence for the entire target revision counts. Retain the original
 * result for other versions without changing the general check list.
 * @param {unknown} value @param {Check[]} checks */
function stabilityOf(value,checks) {
  if(!value || typeof value!=='object' || !('stability' in value) || value.stability==null) return null;
  const ref=revision(value.stability);
  /** @type {Set<string>} */
  const names=new Set();
  const items=list(value.stability,'items').map(item=>{
    const name=text(item,'name'),label=text(item,'label');
    const matches=checks.filter(c=>c.name===name);
    if(matches.length!==1 || names.has(name)) throw Error('Varje stabilitetskrav behöver en unik kontroll');
    names.add(name);
    if(label.length>60) throw Error('För lång etikett för stabilitetskrav');
    const basis=matches[0];
    if(basis.state==='pending') {
      if(item && typeof item==='object' && (('ref' in item && item.ref!=null) || ('at' in item && item.at!=null))) {
        throw Error('En oprövad kontroll saknar provversion och provtid');
      }
      return {...basis,label,ref:null,at:null,previous:null};
    }
    const tested=revision(item),at=date(item);
    /** @type {State} */
    const state=tested===ref?basis.state:'pending';
    return {...basis,label,ref:tested,at,state,previous:tested===ref?null:basis.state};
  });
  const {pass,all:total}=totals(items);
  return {ref,items,pass,total,percent:Math.floor(100*pass/total)};
}

/** Follow a verified replacement of the target without rewriting its evidence.
 * @param {Report} snapshot */
export function displayedStability({stability,desktop,checks}) {
  if(!stability || !desktop || desktop.installed!==desktop.candidate || stability.ref!==desktop.previous) {
    return stability;
  }
  return stabilityOf({stability:{ref:desktop.installed,items:stability.items}},checks);
}

export const desktopSteps=[
  {step:'backup',name:'Säkerhetskopia'},
  {step:'build',name:'Nya programfiler'},
  {step:'profile',name:'Prov med kopierad profil'},
  {step:'swap',name:'Byte i din installation'},
  {step:'startup',name:'Start i separat testprofil'},
];

/** Require consecutive observations from the same Windows update.
 * @param {unknown} value @param {{name:string,ref:string}[]} versions */
function desktopOf(value,versions) {
  if(!value || typeof value!=='object' || !('desktop' in value) || value.desktop==null) return null;
  const record=value.desktop;
  const previous=revision({ref:field(record,'previous')}), candidate=revision({ref:field(record,'candidate')});
  if(previous===candidate) throw Error('Uppdateringen saknar en ny version');
  let last=-Infinity;
  const events=list(record,'events').map((item,i)=>{
    const step=text(item,'step'),ref=revision(item),at=date(item);
    if(step!==desktopSteps[i]?.step || ref!==(i?candidate:previous) || Date.parse(at)<last) {
      throw Error('Kontrollera stegen för uppdateringen av Windows-appen');
    }
    last=Date.parse(at);
    return {step,ref,at,note:text(item,'note')};
  });
  const installed=events.some(item=>item.step==='swap') ? candidate : previous;
  const rows=versions.filter(v=>v.name==='Installerad Windows-version');
  if(rows.length!==1 || rows[0].ref!==installed.slice(0,8)) throw Error('Kontrollera installerad Windows-version');
  return {previous,candidate,events,installed};
}

/** Pick only the presentation fields from a hand-written report. @param {unknown} value */
export function report(value) {
  const work=activity(field(value,'work'));
  const checks=list(value,'checks').map(check);
  const keys=new Set(checks.map(c=>c.group+'\n'+c.name));
  if (keys.size!==checks.length) throw Error('Dubblett bland prov');
  const versions=list(value,'versions').map(v=>({name:text(v,'name'),ref:text(v,'ref'),detail:text(v,'detail')}));
  const plan=list(value,'plan').map(p=>({
    name:text(p,'name'), items:list(p,'items').map(item=>text({item},'item'))
  }));
  const history=list(value,'history').map(h=>({at:date(h),text:text(h,'text')}))
    .sort((a,b)=>Date.parse(b.at)-Date.parse(a.at));
  const files=typeof value==='object' && value!==null && 'images' in value ? value.images : null;
  const images=examples.map(e=>e.file).filter(f=>Array.isArray(files) && files.includes(f));
  const run=progress(typeof value==='object' && value!==null && 'run' in value ? value.run : null);
  const past=typeof value==='object' && value!==null && 'past' in value && value.past ? pastRows(value.past) : null;
  const peer=typeof value==='object' && value!==null && 'peer' in value && value.peer!=null ? partner(value.peer) : null;
  const peerProblem=typeof value==='object' && value!==null && 'peerProblem' in value && value.peerProblem===true;
  const note=decision(value);
  const review=note && note.ref===peer?.ref ? note : null;
  const measured=typeof value==='object' && value!==null && 'comparison' in value && value.comparison!=null
    ? comparison(value.comparison) : null;
  const meaning=typeof value==='object' && value!==null && 'meaning' in value && value.meaning!=null
    ? meaningResults(value.meaning) : null;
  return {work,checks,versions,plan,history,images,run,past,peer,peerProblem,review,comparison:measured,meaning,
    digest:digestOf(value),handover:handoverOf(value,checks),stability:stabilityOf(value,checks),
    desktop:desktopOf(value,versions),swarm:swarmOf(value)};
}

const minute=60000;

/** @param {{active:boolean,at:string}} work @param {number} now */
export function current(work,now) {
  const age=now-Date.parse(work.at);
  return work.active && age>=-minute && age<10*minute;
}

/** @param {string} at @param {number} now */
export function observedAge(at,now) {
  const age=now-Date.parse(at);
  if(!Number.isFinite(age) || age < -minute) return 'kontrollera klockan';
  const minutes=Math.floor(age/minute);
  if(minutes<1) return 'nyss';
  if(minutes<60) return minutes===1?'1 minut sedan':minutes+' minuter sedan';
  const hours=Math.floor(minutes/60);
  if(hours<24) {
    if(minutes%60) return hours+' h '+minutes%60+' min sedan';
    return hours===1?'1 timme sedan':hours+' timmar sedan';
  }
  const days=Math.floor(hours/24);
  return days===1?'1 dag sedan':days+' dagar sedan';
}

/** @param {NonNullable<Report['review']>} review @param {number} now @param {boolean} offline */
export function reviewState(review,now,offline) {
  if(review.state!=='reading') return review.state;
  return !offline && current({active:true,at:review.at},now) ? 'reading' : 'reported';
}

/** @param {Check[]} checks */
export function totals(checks) {
  const count={pass:0,partial:0,fail:0,pending:0,all:checks.length};
  for (const c of checks) count[c.state]++;
  return count;
}

/** @param {Check[]} checks @param {Filter} filter @param {string[]} [names] */
export function selectChecks(checks,filter,names) {
  return checks.filter(c=>(!names || names.includes(c.name)) &&
    (filter==='all' || (filter==='open' ? c.state!=='pass' : c.state===filter)));
}

/** @param {Report['plan']} plan */
export function goalCount(plan) {
  return plan.reduce((sum,group)=>sum+group.items.length,0);
}
