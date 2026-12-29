// @ts-check
import {board,goals,stages} from './ledger.sv.mjs';

/** @param {string} source @param {{name:string,items:string[]}[]} plan */
export function ledger(source,plan) {
  const rows=source.split(/\r?\n/).filter(line=>line.startsWith('| ')).map(line=>line.split('|').slice(1,-1).map(s=>s.trim()));
  const items=rows.filter(row=>/^#\d+$/.test(row[0]));
  const targets=rows.filter(row=>/^G\d+$/.test(row[0]));
  const areas=rows.filter(row=>/^\d+ /.test(row[0]));
  const labels=plan.flatMap(group=>group.items.map(name=>({name,group:group.name})));
  if(items.length!==board.length || targets.length!==goals.length || labels.length!==goals.length || areas.length!==stages.length) {
    throw Error('Stäm av dokumentens numrering med de svenska texterna');
  }

  /** @param {string[]} row @param {string} id */
  function install(row,id) {
    if(row.length!==5 || row[0]!==id || !['None','Local'].includes(row[4])) throw Error('Ändrad post '+id);
    return row[4];
  }
  return {
    board:board.map(([name,note,next],i)=>{
      const id='#'+(i+1);
      return {id,name,note,next,install:install(items[i],id),group:'Överlämning'};
    }),
    goals:goals.map(([note,next],i)=>{
      const id='G'+(i+1);
      return {id,...labels[i],note,next,install:install(targets[i],id)};
    }),
    stages:stages.map(([name,next],i)=>{
      const row=areas[i];
      if(row.length!==4 || !row[0].startsWith((i+1)+' ') || !row.slice(1,3).every(s=>/^[\d ,–-]+$/.test(s))) {
        throw Error('Ändrad områdeslista');
      }
      return {id:'S'+(i+1),name,group:'Områden',install:'Group',next,note:'Punkter '+row[1]+' · Mål '+row[2]};
    })
  };
}
