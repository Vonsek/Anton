// @ts-check
import {createServer} from 'node:http';
import {lstatSync,readFileSync} from 'node:fs';
import {join,extname} from 'node:path';
import {pathToFileURL} from 'node:url';
import {allowed} from './publish.mjs';
import {testCounts} from './run.mjs';
import {partner,report} from './status.mjs';

const types=new Map([
  ['.ttf','font/ttf'],['.png','image/png'],['.txt','text/plain; charset=utf-8'],
  ['.html','text/html; charset=utf-8'],['.mjs','text/javascript; charset=utf-8'],
  ['.css','text/css; charset=utf-8'],['.json','application/json; charset=utf-8']
]);

/** A revision belongs to the receipt, never to the current branch tip.
 * @param {string} receipt */
function receiptRevision(receipt) {
  const path=receipt+'.revision';
  const file=lstatSync(path,{throwIfNoEntry:false});
  if(!file?.isFile() || file.size>64) return undefined;
  const ref=readFileSync(path,'utf8').trim();
  return /^[a-f0-9]{40}$/.test(ref) ? ref : undefined;
}

/** @param {string} receipt */
function counters(receipt) {
  try {
    const file=lstatSync(receipt);
    if(file.isFile() && file.size<=4*1024*1024) {
      const run=testCounts(readFileSync(receipt,'utf8'));
      return run && {...run,at:file.mtime.toISOString(),ref:receiptRevision(receipt)};
    }
    console.warn('Oväntad storlek eller typ för testloggen');
  } catch(error) {
    console.warn('Avstår från att visa provräknaren',error);
  }
  return null;
}

/** @param {string|undefined} source */
function readPartner(source) {
  if(!source) return {peer:null,peerProblem:false};
  try {
    const file=lstatSync(source,{throwIfNoEntry:false});
    if(!file) return {peer:null,peerProblem:false};
    if(!file.isFile() || file.size>8192) throw Error('Fel filtyp eller storlek');
    const record=JSON.parse(readFileSync(source,'utf8').replace(/^\uFEFF/,''));
    return {peer:partner(record),peerProblem:false};
  } catch(error) {
    // Keep serving the main report even during a partial write. Never copy
    // the file or a JSON parse error into the public response.
    return {peer:null,peerProblem:true};
  }
}

/** Serve only the export on this computer.
 * @param {string} dir @param {number} port @param {string} [receipt] @param {string} [partnerFile] */
export function listen(dir,port,receipt,partnerFile) {
  if(!lstatSync(dir).isDirectory()) throw Error('Saknar webbplatsens mapp');
  return createServer((request,response)=>{
    response.setHeader('X-Content-Type-Options','nosniff');
    response.setHeader('Content-Security-Policy',"default-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'; object-src 'none'");
    response.setHeader('Cache-Control','no-store');
    if(request.method!=='GET' && request.method!=='HEAD') {
      response.writeHead(405,{'Allow':'GET, HEAD'}).end();
      return;
    }
    const route=request.url?.split('?')[0]??'';
    const name=route==='/'?'index.html':route.slice(1);
    const type=types.get(extname(name));
    if(!route.startsWith('/') || !allowed.has(name) || !type) {
      response.writeHead(404).end();
      return;
    }
    try {
      const file=join(dir,name);
      if(!lstatSync(file).isFile()) throw Error('Fel filtyp');
      let body=readFileSync(file);
      if(name==='report.json') {
        const snapshot=report({...JSON.parse(body.toString('utf8')),...readPartner(partnerFile)});
        body=Buffer.from(JSON.stringify({...snapshot,run:receipt?counters(receipt):null}));
      }
      response.writeHead(200,{'Content-Type':type,'Content-Length':body.length});
      response.end(request.method==='HEAD'?undefined:body);
    } catch (error) {
      console.error('Kunde inte läsa',name,error);
      response.writeHead(503).end();
    }
  }).listen(port,'127.0.0.1');
}

if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  const [, ,dir,value,receipt,partnerFile]=process.argv;
  const port=Number(value);
  if(!dir || !Number.isInteger(port) || port<1024 || port>65535) throw Error('Ange webbmapp och lokal port');
  listen(dir,port,receipt==='-'?undefined:receipt,partnerFile).on('listening',()=>console.log('Anton · 127.0.0.1:'+port));
}
