import assert from 'node:assert/strict';
import test from 'node:test';
import {testCounts} from './run.mjs';
import {progress} from './status.mjs';

const start='8 tests, 2 passed under the guard, 2 parts for the rest\r\n';
const part='jarvis-f0123456789abcde-0                 14 s  2 passed, 1 failed, 0 ignored\r\n';
const done='jarvis_core-f0123456789abcde-2             3 s  2 passed, 0 failed, 1 ignored\r\n';
test('only final part summaries count and reported details remain private',()=>{
  const text=start+part+'threads from private data\nFAILED something\n'+part;
  assert.deepEqual(testCounts(text),{total:8,passed:4,failed:1,ignored:0,state:'running'});
  assert.equal(progress(testCounts(text))?.counted,5);
  assert.equal(testCounts(start+part.slice(0,-3))?.passed,2);
  assert.equal(testCounts(start+part+done)?.state,'running');
  assert.equal(testCounts(start+part+done+'FAILED: 6 passed, 1 failed, 1 ignored of 8 tests in 10 s\n')?.state,'failed');
});
test('a process can fail without reporting any individual failed tests',()=>{
  assert.equal(testCounts(start+'FAILED: 6 passed, 0 failed, 1 ignored of 8 tests in 10 s\n')?.state,'failed');
  assert.equal(testCounts(start+'OK: 7 passed, 0 failed, 1 ignored of 8 tests in 10 s\n')?.state,'ok');
  assert.equal(testCounts('starting\n'),null);
  assert.equal(testCounts(start+'OK: 5 passed, 0 failed, 1 ignored of 8 tests in 10 s\n'),null);
  assert.equal(testCounts(start+'OK: 7 passed, 0 failed, 1 ignored of 10 tests in 10 s\n'),null);
  assert.equal(testCounts(start+'OK: 7 passed, 1 failed, 0 ignored of 8 tests in 10 s\n'),null);
  assert.equal(progress({total:6,passed:-1,failed:0,ignored:0,state:'running'}),null);
  assert.equal(progress({total:6,passed:1,failed:0,ignored:6,state:'failed'}),null);
});
