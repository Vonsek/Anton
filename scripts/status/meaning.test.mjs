// @ts-check
import test from 'node:test';
import assert from 'node:assert/strict';
import {compareMeaning} from './meaning.mjs';

const base='1'.repeat(40),ref='2'.repeat(40),at='2026-12-26T14:00:00Z';
/** @param {boolean} dev @param {number} found */
function cases(dev,found) {
  const size=dev?8:24,empty=dev?4:8,offset=dev?0:8;
  const lines=Array.from({length:size+empty},(_,i)=>{
    const goal=i<size?'Some('+(i+offset)+')':'None';
    const chosen=i<found?String(i+offset):i===size?'1':'';
    return 'MEANING query='+(i+1)+' target='+goal+' hit='+(i<found)+' shown=['+chosen+']';
  });
  return [...lines,'MEANING TOTAL dev='+dev+' hits='+found+'/'+size+' extra=1 quiet='+(empty-1)+'/'+empty+' first_us=4300 warm_median_us=911 max_us=3210'].join('\n');
}

const before=cases(true,2)+'\n'+cases(false,4);
const after=cases(true,7)+'\n'+cases(false,15);
const log='unused sensitive text\n';
test('the frozen development and evaluation groups stay separate, including false positives',()=>{
  const result=compareMeaning(base,log+before,ref,after,at);
  assert.equal(result.test.before.hits,4);
  assert.equal(result.test.after.hits,15);
  assert.equal(result.test.after.extra,1);
  assert.equal(result.test.before.quiet,7);
  assert.equal(result.study.before.hits,2);
  assert.equal(result.study.after.hits,7);
  assert.equal(result.study.after.medianUs,911);
  assert.doesNotMatch(JSON.stringify(result),/sensitive|shown|target/);
});
test('a missing, repeated, inconsistent or interrupted measurement is rejected',()=>{
  for(const sample of [cases(true,6),after+'\n'+after,after.replace('query=3','query=2'),
    after.replace('target=Some(1)','target=Some(2)'),after.replace('shown=[2]','shown=[]'),
    after.replace('hits=15','hits=23'),after.replace('extra=1','extra=0'),
    after.replace('quiet=7','quiet=8'),after.replace('max_us=3210','max_us=810'),
    'Local question comparison skipped: Busy\n'+after]) {
    assert.throws(()=>compareMeaning(base,before,ref,sample,at));
  }
});
