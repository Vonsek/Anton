import assert from 'node:assert/strict';
import test from 'node:test';
import {readFileSync} from 'node:fs';
import {join} from 'node:path';
import {ledger} from './ledger.mjs';
import {included,pastRows,subset} from './status.mjs';
import {parsePlan} from './publish.mjs';

const root=join(import.meta.dirname,'../../docs/plan');
const plan=parsePlan(readFileSync(join(root,'anton.md'),'utf8'));
const record=readFileSync(join(root,'acceptance.md'),'utf8');
test('the 77 handover items, 34 goals and nine cross-cutting stages have independent counts',()=>{
  const past=pastRows(ledger(record,plan));
  assert.equal(past.board.length,77);
  assert.equal(past.goals.length,34);
  assert.equal(past.stages.length,9);
  assert.equal(past.board.filter(x=>x.install==='Local').length,59);
  assert.equal(included(past.board),59);
  assert.equal(included(past.goals),31);
  assert.equal(past.goals.filter(x=>x.install==='Local').length,31);
  assert.equal(past.goals[7].name,plan[1].items[0]);
  assert.match(past.goals[7].next,/enheter/);
  assert.ok(past.board.every(x=>x.note && x.next));
  assert.equal(past.stages[4].name,'Minne');
  assert.match(past.stages[4].note,/42, 57/);
  assert.equal(subset(past.board,'#42').length,1);
  assert.match(subset(past.board,' #42 ')[0].name,/Minne/);
  assert.equal(subset(past.goals,'g21')[0].install,'None');
  assert.equal(subset(past.stages,'MINNE')[0].id,'S5');
  assert.equal(subset(past.board,'').length,77);
  assert.equal(subset(past.board,'#99').length,0);
});
test('a shifted record or omitted goals cannot be presented under the wrong label',()=>{
  assert.throws(()=>ledger(record.replace('| #42 |','| #41 |'),plan));
  assert.throws(()=>ledger(record,plan.slice(1)));
  assert.throws(()=>ledger(record.replace('| G21 |','| g21 |'),plan));
  assert.throws(()=>ledger(record.replace('| 9 Experience |','| 10 Experience |'),plan));
});
