import test from 'node:test';
import assert from 'node:assert/strict';
import {displayedStability,report} from './status.mjs';

const ref='a'.repeat(40), other='a'.repeat(39)+'b', at='2026-12-26T14:00:00Z';
const sample={
  work:{at,title:'Prov',text:'I testprofil.',next:'Upprepa.',active:false},
  versions:[{name:'I drift',ref:other.slice(0,8),detail:'Tidigare version'}],
  plan:[{name:'App',items:['Start']}],history:[{at,text:'Körde prov.'}],
  checks:['pass','pass','fail','partial','pending','pass'].map((state,i)=>({
    name:'Prov '+i,state,group:'App',detail:'Prov i testprofil.'
  }))
};
const items=sample.checks.slice(0,5).map(({name,state},i)=>({
  name,label:'Krav '+i,...(state==='pending'?{}:{ref:i===1?other:ref,at})
}));
const stability={ref,items};

test('all selected requirements stay in the denominator, only current passes count',()=>{
  const view=report({...sample,stability});
  const score=view.stability;
  assert.ok(score);
  assert.deepEqual([score.pass,score.total,score.percent],[1,5,20]);
  assert.deepEqual(score.items.map(c=>c.state),['pass','pending','fail','partial','pending']);
  assert.equal(score.items[1].previous,'pass');
  assert.equal(score.items[1].ref,other);
  assert.equal(score.items[1].at,at);
  assert.equal(score.items[4].at,null);
  assert.equal(view.checks[1].state,'pass');
  assert.deepEqual(report(JSON.parse(JSON.stringify(view))),view);
  const changed=report({...view,stability:{...score,ref:'b'.repeat(40)}});
  assert.equal(changed.stability?.percent,0);
  assert.equal(changed.stability?.total,5);
});

test('optional evidence is redacted and cannot override a check or score',()=>{
  assert.equal(report(sample).stability,null);
  const forged={...items[2],state:'pass',log:'omit-this'};
  const score=report({...sample,stability:{ref,items:[forged],percent:100}}).stability;
  assert.equal(score?.percent,0);
  assert.equal(score?.items[0].state,'fail');
  assert.doesNotMatch(JSON.stringify(score),/omit-this/);
  assert.equal(report({...sample,stability:{ref,items:[items[0]]}}).stability?.percent,100);
});

test('installing the app and selecting a new target are independent of retesting checks',()=>{
  const candidate='b'.repeat(40);
  const events=['backup','build','profile','swap'].map((step,i)=>({
    step,ref:i===0?ref:candidate,at:new Date(Date.parse(at)+i*1000).toISOString(),note:'Testprofil'
  }));
  const installed=report({...sample,stability,
    versions:[{name:'Installerad Windows-version',ref:candidate.slice(0,8),detail:'Ny app'}],
    desktop:{previous:ref,candidate,events}
  });
  assert.equal(installed.desktop?.installed,candidate);
  assert.equal(installed.stability?.ref,ref);
  assert.equal(installed.stability?.pass,1);
  const saved=structuredClone(installed);
  const visible=displayedStability(installed);
  assert.equal(visible?.ref,candidate);
  assert.equal(visible?.pass,0);
  assert.equal(visible?.items[0].previous,'pass');
  assert.deepEqual(installed,saved);
  const changed=report({...installed,stability:{ref:candidate,items}});
  assert.deepEqual(visible,changed.stability);
  assert.equal(changed.stability?.pass,0);
  assert.equal(changed.stability?.total,5);

  const retests=items.map((item,i)=>i===1 || i===4?item:{
    ...item,ref:candidate,at:new Date(Date.parse(at)+60000+i*1000).toISOString()
  });
  const updated=report({...changed,stability:{ref:candidate,items:retests}});
  const score=updated.stability;
  assert.ok(score);
  assert.deepEqual(score.items.map(row=>row.state),['pass','pending','fail','partial','pending']);
  assert.deepEqual(score.items.map(row=>row.at),retests.map(row=>row.at??null));
  assert.equal(score.items[1].previous,'pass');
  assert.deepEqual([score.pass,score.total,score.percent],[1,5,20]);
  assert.deepEqual(report(JSON.parse(JSON.stringify(updated))),updated);
  const pending=sample.checks.map((row,i)=>i===0?{...row,state:'pending'}:row);
  assert.throws(()=>report({...updated,checks:pending}),/oprövad/);
  const reset=retests.map((item,i)=>i===0?{name:item.name,label:item.label}:item);
  const next=report({...updated,checks:pending,stability:{ref:candidate,items:reset}});
  assert.equal(next.stability?.percent,0);
  assert.equal(next.stability?.total,5);
});

test('re-reading an old full score cannot carry it over to a different target',()=>{
  const previous=report({...sample,stability:{ref,items:[items[0]]}});
  assert.equal(previous.stability?.percent,100);
  const saved=report(JSON.parse(JSON.stringify(previous)));
  assert.equal(saved.stability?.percent,100);
  const next=report({...saved,stability:{...saved.stability,ref:other}});
  assert.equal(next.stability?.percent,0);
  assert.equal(next.stability?.items[0].previous,'pass');
  assert.equal(report({...saved,stability:null}).stability,null);
  assert.throws(()=>report({...saved,stability:{ref:other,items:[]}}));
});

test('no rounded 100 percent when one of 201 requirements is open',()=>{
  const checks=Array.from({length:201},(_,i)=>({...sample.checks[i===200?4:0],name:String(i)}));
  const list=checks.map(({name},i)=>({...items[i===200?4:0],name}));
  assert.equal(report({...sample,checks,stability:{ref,items:list}}).stability?.percent,99);
});

test('reject ambiguous names, broken evidence, untested claims and unsafe labels',()=>{
  const first=items[0];
  for(const entry of [{...first,ref:'a'}, {...first,at:'2026-12-26T14:00:00'}, {...first,at:null},
    {...first,ref:null}, {...first,label:'x'.repeat(61)}, {...first,label:'https://example.test'},
    {...first,name:'Saknas'}, {...items[4],ref,at}]) {
    assert.throws(()=>report({...sample,stability:{ref,items:[entry]}}));
  }
  assert.throws(()=>report({...sample,stability:{ref:'a',items}}));
  assert.throws(()=>report({...sample,stability:{ref,items:[]}}));
  assert.throws(()=>report({...sample,stability:{ref,items:[first,first]}}));
  const checks=[...sample.checks,{...sample.checks[0],group:'Annat'}];
  assert.throws(()=>report({...sample,checks,stability}));
});
