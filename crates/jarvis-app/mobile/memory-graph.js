'use strict';
// A page of the phone's already-filtered window, newest first. The ring is a
// time axis. Only a source with verified notes gets an outward connection.
/** @param {readonly string[]} ids @param {string|null} selected */
function memoryGraph(ids,selected) {
  // 280 logical pixels. Allow for square 44 px hit targets, even on diagonals.
  const places = [
    [140,72,140,24], [200,106,250,82], [200,174,250,198],
    [140,208,140,256], [80,174,30,198], [80,106,30,82]
  ];
  const size = places.length;
  const index = selected === null ? 0 : Math.max(0,ids.indexOf(selected));
  const start = index - index % size;
  const page = ids.slice(start,start+size);
  const nodes = page.map((id,i)=>{
    const [x,y,a,b] = places[Math.floor(i*size/page.length)];
    return {id,index:start+i,source:{x,y},memory:{x:a,y:b}};
  });
  return {nodes,selected:ids[index]??null,newer:ids[start-size]??null,older:ids[start+size]??null};
}
if (typeof module !== 'undefined') module.exports = memoryGraph;
