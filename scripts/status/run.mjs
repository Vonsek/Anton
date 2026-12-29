// @ts-check
// The only information that crosses from scripts/run_tests.py is a set of
// counters and the runner's verdict. Test names and failure messages stay local.
import {progress} from './status.mjs';
/** @typedef {import('./status.mjs').Run} Run */

/** @param {string} text @returns {Run|null} */
export function testCounts(text) {
  const start=/^(\d+) tests, (\d+) passed under the guard, \d+ parts for the rest\r?$/m.exec(text);
  if(!start) return null;
  const total=Number(start[1]);
  /** @type {Run} */
  let result={total,passed:Number(start[2]),failed:0,ignored:0,state:'running'};
  const seen=new Set();
  for (const line of text.split(/\r?\n/)) {
    const end=/^(OK|FAILED): (\d+) passed, (\d+) failed, (\d+) ignored of (\d+) tests in \d+ s$/.exec(line);
    if(end) {
      if(Number(end[5])!==total) return null;
      result={total,passed:Number(end[2]),failed:Number(end[3]),ignored:Number(end[4]),state:end[1]==='OK'?'ok':'failed'};
      break;
    }
    const part=/^([\w-]+-[a-f\d]{16}-\d+)\s+\d+ s\s+(\d+) passed, (\d+) failed, (\d+) ignored$/.exec(line);
    if(!part || seen.has(part[1])) continue;
    seen.add(part[1]);
    result.passed+=Number(part[2]);
    result.failed+=Number(part[3]);
    result.ignored+=Number(part[4]);
  }
  return progress(result) ? result : null;
}
