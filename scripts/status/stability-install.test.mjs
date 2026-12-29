import assert from 'node:assert/strict';
import test from 'node:test';
import {report} from './status.mjs';

// Exercise the real page refresh path with no browser, network or server.
class Element {
  /** @type {unknown[]} */
  children=[];
  /** @type {null | (()=>Promise<void>)} */
  onclick=null;
  hidden=false;
  textContent='';
  dataset={};
  classList={toggle(){}};
  get childElementCount(){return this.children.length}
  /** @param {...unknown} nodes */
  append(...nodes){this.children.push(...nodes)}
  /** @param {...unknown} nodes */
  replaceChildren(...nodes){this.children=nodes}
  setAttribute(){}
  removeAttribute(){}
}

test('a verified app swap retires the previous 100 percent from the current view',async t=>{
  const previous='a'.repeat(40),candidate='b'.repeat(40),at='2026-12-26T14:00:00Z';
  const events=['backup','build','profile','swap'].map((step,i)=>({
    step,ref:i===0?previous:candidate,at:new Date(Date.parse(at)+1000*(i+1)).toISOString(),note:'Verifierad'
  }));
  /** @param {boolean} swapped */
  const snapshot=swapped=>report({
    work:{at,title:'Prov',text:'I testprofil.',next:'Upprepa.',active:false},
    versions:[{name:'Installerad Windows-version',ref:(swapped?candidate:previous).slice(0,8),detail:'Verifierad'}],
    desktop:{previous,candidate,events:swapped?events:events.slice(0,3)},
    plan:[{name:'App',items:['Start']}],history:[{at,text:'Körde prov.'}],
    checks:[{name:'Start',state:'pass',group:'App',detail:'Separat testprofil.'}],
    stability:{ref:previous,items:[{name:'Start',label:'Omstart',ref:previous,at}]}
  });
  let current=snapshot(false);
  /** @type {Map<string,Element>} */
  const nodes=new Map();
  /** @param {string} id */
  function node(id) {
    const element=nodes.get(id)??new Element();
    nodes.set(id,element);
    return element;
  }
  const document={getElementById:node,createElement:()=>new Element(),querySelectorAll:()=>[],addEventListener(){}};
  const window=new EventTarget();
  Object.assign(window,{scrollTo(){}});
  const location={hash:'#oversikt'};
  for(const [key,value] of Object.entries({document,window,location})) {
    Object.defineProperty(globalThis,key,{value,configurable:true});
    t.after(()=>{Reflect.deleteProperty(globalThis,key)});
  }
  t.mock.method(globalThis,'setInterval',()=>0);
  t.mock.method(globalThis,'fetch',async()=>Response.json(current));
  await import('./page.mjs');
  await new Promise(resolve=>setImmediate(resolve));
  const link=node('stabilityLink');
  assert.equal(current.desktop?.installed,previous);
  assert.equal(link.hidden,false);
  assert.match(link.textContent,/1 av 1 godkända \(100 %\)/);
  const refresh=node('refresh').onclick;
  assert.ok(refresh);
  await t.test('a candidate can be selected before the swap',async()=>{
    const prepared=current;
    current=report({...prepared,stability:{...prepared.stability,ref:candidate}});
    await refresh();
    assert.equal(node('installedRef').textContent,'aaaaaaaa');
    assert.match(link.textContent,/0 av 1 godkända \(0 %\).*bbbbbbbb/);
    assert.match(node('stabilityResult').textContent,/bbbbbbbb.*Installerad version aaaaaaaa/);
    current=prepared;
    await refresh();
    assert.match(link.textContent,/1 av 1 godkända \(100 %\)/);
  });
  current=snapshot(true);
  assert.equal(current.desktop?.installed,candidate);
  await refresh();
  assert.equal(node('error').hidden,true);
  assert.equal(node('installedRef').textContent,'bbbbbbbb');
  assert.equal(link.hidden,false);
  await t.test('the overview switches to the verified installation',()=>{
    assert.doesNotMatch(link.textContent,/100\s*%/);
    assert.match(link.textContent,/bbbbbbbb/);
  });
  location.hash='#prov/stabilitet';
  window.dispatchEvent(new Event('hashchange'));
  const result=node('stabilityResult');
  await t.test('the detailed view keeps the old observation open for a retest',()=>{
    assert.equal(node('stability').hidden,false);
    assert.match(result.textContent,/0 av 1 godkända \(0 %\).*bbbbbbbb/);
    assert.match(JSON.stringify(node('checks')),/Prova igen/);
  });
  await t.test('a completed retest counts for the installed version without changing the saved target',async()=>{
    const tested={name:'Start',label:'Omstart',ref:candidate,at:'2026-12-26T14:01:00Z'};
    current=report({...current,stability:{ref:previous,items:[tested]}});
    assert.equal(current.stability?.ref,previous);
    assert.equal(current.stability?.percent,0);
    await refresh();
    assert.equal(node('error').hidden,true);
    assert.match(link.textContent,/1 av 1 godkända \(100 %\).*bbbbbbbb/);
    assert.match(result.textContent,/1 av 1 godkända \(100 %\).*bbbbbbbb/);
    assert.doesNotMatch(JSON.stringify(node('checks')),/Prova igen/);
  });
});
