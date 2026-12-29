// @ts-check
// Offline only. Compare the three series by question and fact before publishing counts.
import {readFileSync,statSync} from 'node:fs';
import {pathToFileURL} from 'node:url';
import {comparison} from './status.mjs';

/** @param {unknown} value @param {string} key @returns {unknown} */
function field(value,key) {
  if(!value || typeof value!=='object' || !Object.hasOwn(value,key)) throw Error('Saknat fält i mätserien');
  return Reflect.get(value,key);
}

/** @param {unknown} value */
function name(value) {
  if(typeof value!=='string' || !value.trim()) throw Error('Ogiltigt id');
  return value;
}

/** @param {unknown} value */
function list(value) {
  if(!Array.isArray(value)) throw Error('Fel format på uppsättningen');
  return value.map(name);
}

/** @param {unknown} value */
function ratio(value) {
  const num=field(value,'num'),den=field(value,'den');
  if(typeof num!=='number' || typeof den!=='number' || !Number.isSafeInteger(num) ||
      !Number.isSafeInteger(den) || num<0 || num>den) throw Error('Fel antal i provet');
  return {num,den};
}

/** @param {unknown} value */
function question(value) {
  const id=name(field(value,'id')),family=name(field(value,'family')),unrelated=field(value,'unrelated');
  const facts=ratio(field(value,'facts')),shown=ratio(field(value,'shown'));
  const missed=list(field(value,'missed_facts')),updates=list(field(value,'missed_updates'));
  if(typeof unrelated!=='boolean' || missed.length!==facts.den-facts.num || new Set(missed).size!==missed.length ||
    new Set(updates).size!==updates.length || updates.some(k=>!missed.includes(k))) throw Error('Inkonsekvent facit');
  return {id,family,unrelated,facts,shown,missed,updates,
    subject:list(field(value,'wrong_subject_leaks')).length,
    workspace:list(field(value,'wrong_workspace_leaks')).length,
    forbidden:list(field(value,'forbidden_source_leaks')).length};
}

/** @param {string} log */
function groups(log) {
  /** @type {Map<string,Map<string,ReturnType<typeof question>>>} */
  const result=new Map();
  const marker='SELECTION_REPORT_JSON: ';
  for(const line of log.split(/\r?\n/)) {
    if(!line.startsWith(marker)) continue;
    /** @type {unknown} */
    const body=JSON.parse(line.slice(marker.length));
    const label=name(field(body,'label')),cases=field(body,'cases');
    if(!Array.isArray(cases) || !cases.length || result.has(label)) throw Error('Tom eller dubblerad mätserie');
    const rows=new Map(cases.map(value=>{
      const row=question(value);
      return [row.id,row];
    }));
    if(rows.size!==cases.length) throw Error('Dubblerad fråga');
    result.set(label,rows);
  }
  if(result.size!==3) throw Error('Förväntade tre uppsättningar');
  return result;
}

/** @param {Map<string,ReturnType<typeof question>>} rows */
function totals(rows) {
  const result={hits:0,correct:0,shown:0,missed:0,subject:0,workspace:0,forbidden:0};
  for(const row of rows.values()) {
    result.hits+=row.facts.num;
    result.correct+=row.shown.num;
    result.shown+=row.shown.den;
    result.missed+=row.updates.length;
    result.subject+=row.subject;
    result.workspace+=row.workspace;
    result.forbidden+=row.forbidden;
  }
  return result;
}

/** @param {string} base @param {string} first @param {string} ref @param {string} second @param {string} at */
export function compareReceipts(base,first,ref,second,at) {
  const left=groups(first),right=groups(second);
  /** @param {string} label */
  function pair(label) {
    const before=left.get(label),after=right.get(label);
    if(!before || !after || before.size!==after.size) throw Error('Skilda frågeuppsättningar');
    let facts=0,gained=0,lost=0;
    for(const [id,a] of before) {
      const b=after.get(id);
      if(!b || a.facts.den!==b.facts.den || a.family!==b.family || a.unrelated!==b.unrelated)
        throw Error('Olikt facit i de två versionerna');
      facts+=a.facts.den;
      gained+=a.missed.filter(k=>!b.missed.includes(k)).length;
      lost+=b.missed.filter(k=>!a.missed.includes(k)).length;
    }
    return {questions:before.size,facts,gained,lost,before:totals(before),after:totals(after)};
  }
  return comparison({base,ref,at,later:pair('later-gt-2h-v1'),near:pair('near-follow-up-lt-2h-v1'),short:pair('short-chat-no-fillers-v1')});
}

if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  const [, ,base,first,ref,second]=process.argv;
  if(!base || !first || !ref || !second) throw Error('Ange de två versionerna och deras testloggar');
  console.log(JSON.stringify(compareReceipts(base,readFileSync(first,'utf8'),ref,readFileSync(second,'utf8'),statSync(second).mtime.toISOString())));
}
