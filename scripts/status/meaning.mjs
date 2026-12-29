// @ts-check
// Offline conversion of manual Rust receipts. The page never receives a log or a message ID.
import {readFileSync,statSync} from 'node:fs';
import {pathToFileURL} from 'node:url';
import {meaningResults} from './status.mjs';

const question=/MEANING query=(\d+) target=(?:Some\((\d+)\)|None) hit=(true|false) shown=\[((?:\d+(?:, \d+)*)?)\]$/;
const total=/MEANING TOTAL dev=(true|false) hits=(\d+)\/(\d+) extra=(\d+) quiet=(\d+)\/(\d+) first_us=(\d+) warm_median_us=(\d+) max_us=(\d+)$/;
/** @param {string} source */
function read(source) {
  if(source.includes('Local question comparison skipped:')) throw Error('Ett uppslag avbröts');
  /** @type {RegExpMatchArray[]} */
  let rows=[];
  /** @type {Map<boolean,{hits:number,extra:number,quiet:number,firstUs:number,medianUs:number,maxUs:number}>} */
  const groups=new Map();
  for(const line of source.split(/\r?\n/)) {
    if(!line.includes('MEANING ')) continue;
    const row=line.match(question);
    if(row) { rows.push(row); continue; }
    const result=line.match(total);
    if(!result) throw Error('Okänd mätrad');
    const dev=result[1]==='true',start=dev?0:8,size=dev?8:24,negative=dev?4:8;
    if(groups.has(dev) || rows.length!==size+negative || Number(result[3])!==size || Number(result[6])!==negative)
      throw Error('Ofullständig eller upprepad serie');
    let hits=0,extra=0,quiet=0;
    for(const [i,entry] of rows.entries()) {
      const expected=i<size?i+start:undefined;
      const shown=entry[4]?entry[4].split(', ').map(Number):[];
      const hit=entry[3]==='true';
      if(Number(entry[1])!==i+1 || entry[2]!==expected?.toString() || new Set(shown).size!==shown.length ||
        shown.some(n=>n>31) || (hit && (expected===undefined || !shown.includes(expected))))
        throw Error('Kontrollera frågeordning och visade utdrag');
      hits+=Number(hit);
      extra+=shown.length-Number(hit);
      quiet+=Number(expected===undefined && shown.length===0);
    }
    if(hits!==Number(result[2]) || extra!==Number(result[4]) || quiet!==Number(result[5]))
      throw Error('Summorna stämmer inte med de enskilda svaren');
    groups.set(dev,{hits,extra,quiet,firstUs:Number(result[7]),medianUs:Number(result[8]),maxUs:Number(result[9])});
    rows=[];
  }
  if(rows.length || groups.size!==2) throw Error('Saknar en mätserie');
  return groups;
}

/** @param {string} base @param {string} first @param {string} ref @param {string} second @param {string} at */
export function compareMeaning(base,first,ref,second,at) {
  const left=read(first),right=read(second);
  /** @param {boolean} dev */
  const pair=dev=>({before:left.get(dev),after:right.get(dev)});
  return meaningResults({base,ref,at,study:pair(true),test:pair(false)});
}

if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  const [, ,base,first,ref,second]=process.argv;
  if(!base || !first || !ref || !second) throw Error('Ange de två versionerna och deras testloggar');
  console.log(JSON.stringify(compareMeaning(base,readFileSync(first,'utf8'),ref,readFileSync(second,'utf8'),statSync(second).mtime.toISOString())));
}
