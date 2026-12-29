// @ts-check
import {existsSync, lstatSync, readFileSync, readdirSync, renameSync, writeFileSync} from 'node:fs';
import {basename, join, resolve} from 'node:path';
import {pathToFileURL} from 'node:url';
import {decision,examples,report} from './status.mjs';
import {ledger} from './ledger.mjs';

const root=import.meta.dirname;
const files=[
  'index.html','page.mjs','status.mjs','site.css','../../assets/glod-poster.png',
  '../../assets/fonts/Manrope-500.ttf','../../assets/fonts/Manrope-650.ttf',
  '../../assets/fonts/instrumentserif.ttf','../../assets/fonts/instrumentserif-OFL.txt',
  '../../assets/fonts/manrope-OFL.txt'
];
export const allowed=new Set([...files.map(s=>basename(s)),...examples.map(e=>e.file),'report.json']);

const headings=new Map([
  ['Memory and judgment','Minne och omdöme'],
  ['Computer','Datorn'],
  ['Overview and voice','Överblick och röst'],
  ['Self-improvement','Självförbättring']
]);

/** @param {string} source */
export function parsePlan(source) {
  /** @type {{name:string,items:string[]}[]} */
  const groups=[];
  for(const line of source.split(/\r?\n/)) {
    if (line.startsWith('## ')) {
      const heading=line.slice(3).trim();
      groups.push({name:headings.get(heading)??heading,items:[]});
    }
    const item=/^- \[[ xX]\] (.+)$/.exec(line);
    if(item) {
      const current=groups.at(-1);
      if(!current) throw Error('Mål utan rubrik');
      current.items.push(item[1]);
    }
  }
  return groups.filter(group=>group.items.length);
}

/** @param {string} target @param {Buffer} data */
function replace(target,data) {
  if(existsSync(target) && data.equals(readFileSync(target))) return;
  const temp=target+'.new';
  writeFileSync(temp,data,{flag:'wx'});
  renameSync(temp,target);
}

/** The destination must be a dedicated site directory. @param {unknown} input @param {string} output */
export function publish(input,output) {
  const dir=resolve(output);
  if (!input || typeof input!=='object' || !lstatSync(dir).isDirectory()) throw Error('Ogiltig indata eller målmapp');
  for (const entry of readdirSync(dir,{withFileTypes:true})) {
    if (!entry.isFile() || !allowed.has(entry.name)) throw Error('Målmappen innehåller andra filer');
  }
  const plan=parsePlan(readFileSync(join(root,'../../docs/plan/anton.md'),'utf8'));
  const images=examples.map(e=>e.file).filter(name=>existsSync(join(dir,name)));
  const past=ledger(readFileSync(join(root,'../../docs/plan/acceptance.md'),'utf8'),plan);
  // The other writer is read at request time. A review only becomes
  // visible when that writer is still reporting the reviewed revision.
  const snapshot=report({...input,plan,images,past,peer:null,peerProblem:false});
  const assets=files.map(file=>({name:basename(file),bytes:readFileSync(join(root,file))}));
  for (const file of assets) replace(join(dir,file.name),file.bytes);
  replace(join(dir,'report.json'),Buffer.from(JSON.stringify({...snapshot,review:decision(input)})));
}

if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  const [, ,source,destination]=process.argv;
  if (!source || !destination) throw Error('Ange en redigerad statusfil och en egen målmapp');
  publish(JSON.parse(readFileSync(source,'utf8').replace(/^\uFEFF/,'')),destination);
}
