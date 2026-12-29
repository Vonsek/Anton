import test from 'node:test';
import assert from 'node:assert/strict';
import {compareReceipts} from './selection.mjs';

const labels=['later-gt-2h-v1','near-follow-up-lt-2h-v1','short-chat-no-fillers-v1'];
const item={
  id:'private case',family:'private family',unrelated:false,facts:{num:1,den:2},shown:{num:1,den:2},
  missed_facts:['first secret'],missed_updates:['first secret'],wrong_subject_leaks:['wrong example'],
  wrong_workspace_leaks:[],forbidden_source_leaks:[]
};
/** @param {typeof item[]} cases @param {string[]} [series] */
function log(cases,series=labels) {
  return ['irrelevant lines',...series.map(label=>'SELECTION_REPORT_JSON: '+JSON.stringify(
    {label,cases,overall:{facts:{num:77,den:100}}}))].join('\r\n');
}
const other={...item,id:'next private case',missed_facts:['second secret'],missed_updates:[]};
const ref='a'.repeat(40),next='b'.repeat(40),at='2026-12-26T14:00:00Z';

test('uses case identities and raw missing evidence, independently of summary totals and order',()=>{
  const changed={...item,missed_facts:['third secret'],missed_updates:[],wrong_subject_leaks:[],shown:{num:1,den:1}};
  const value=compareReceipts(ref,log([item,other]),next,log([other,changed],[...labels].reverse()),at);
  const a=value.later;
  assert.deepEqual([a.questions,a.facts,a.gained,a.lost],[2,4,1,1]);
  assert.deepEqual(a.before,{hits:2,correct:2,shown:4,missed:1,subject:2,workspace:0,forbidden:0});
  assert.deepEqual(a.after,{hits:2,correct:2,shown:3,missed:0,subject:1,workspace:0,forbidden:0});
  assert.doesNotMatch(JSON.stringify(value),/private|secret|wrong example|irrelevant/);
});

test('rejects repeated or missing results, mismatched questions and impossible counts',()=>{
  const first=log([item]);
  for(const candidate of [first+'\n'+first,log([item],labels.slice(1)),log([item,item]),log([other]),
    log([{...item,family:'another'}]),log([{...item,facts:{num:1,den:1}}]),
    log([{...item,shown:{num:2,den:1}}]),log([{...item,missed_facts:[]}]),
    log([{...item,missed_updates:['not a missing fact']}])]) {
    assert.throws(()=>compareReceipts(ref,first,next,candidate,at));
  }
});
