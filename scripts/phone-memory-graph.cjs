// Run with node --test scripts/phone-memory-graph.cjs
'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const memoryGraph = require('../crates/jarvis-app/mobile/memory-graph.js');
const list = Array.from({length:61},(_,i)=>'id-'+i);

test('the first page follows incoming messages, manual selection follows the source',()=>{
  const recent = memoryGraph(list,null);
  assert.deepEqual(recent.nodes.map(n=>n.id),list.slice(0,6));
  assert.equal(recent.selected,list[0]);
  assert.equal(recent.newer,null);
  assert.equal(recent.older,list[6]);
  const page = memoryGraph(list,recent.older);
  assert.deepEqual(page.nodes.map(n=>n.id),list.slice(6,12));
  assert.equal(page.older,list[12]);
  assert.equal(page.newer,list[0]);
  assert.equal(memoryGraph(['new',...list],page.selected).selected,list[6]);
  assert.equal(memoryGraph(['new',...list],null).selected,'new');
  assert.equal(memoryGraph(list.slice(1),recent.selected).selected,list[1]);
  assert.equal(memoryGraph(list,list[60]).older,null);
  assert.deepEqual(memoryGraph([],page.selected).nodes,[]);
});

test('both message and memory targets stay 44 pixels apart on a narrow phone',()=>{
  for (let count=1;count<=6;count++) {
    const {nodes}=memoryGraph(list.slice(0,count),null);
    const points=nodes.flatMap(n=>[n.source,n.memory]);
    for (const [i,p] of points.entries()) {
      assert.ok(Math.min(p.x,p.y,280-p.x,280-p.y)>=22);
      for (const q of points.slice(i+1)) {
        assert.ok(Math.max(Math.abs(p.x-q.x),Math.abs(p.y-q.y))>=44,'touch targets overlap');
      }
    }
  }
});
