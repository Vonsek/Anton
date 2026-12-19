// @ts-check
// Run through a separate file. An eval string can be inherited by test
// children and replace the file that was supposed to run.
'use strict';
const fs = require('node:fs');
const path = require('node:path');
const { run } = require('node:test');

/** @param {string} root @returns {string[]} */
function suites(root) {
  /** @type {string[]} */
  const paths = [];
  if (!fs.existsSync(root)) return paths;
  for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
    const file = path.join(root, entry.name);
    if (entry.isDirectory() && entry.name !== 'node_modules') {
      paths.push(...suites(file));
    } else if (entry.isFile() && /(?:^test-|(?:^|\.)(?:test|spec)\.)/.test(entry.name)
        && /\.[cm]?js$/.test(entry.name)) {
      paths.push(path.resolve(file));
    }
  }
  return paths;
}

async function verify() {
  const files = ['test', 'tests'].flatMap(suites).sort();
  if (!files.length) throw new Error('No node:test files found in test/ or tests/.');
  const pending = new Set(files);
  let passed = 0;
  let success = false;
  const stream = run({ files, concurrency: 1, timeout: 120_000 });
  for await (const event of stream) {
    if (event.type === 'test:fail') {
      const { name, details } = event.data;
      console.error(name, details.error?.message);
    } else if (event.type === 'test:summary') {
      const { file, success: ok, counts } = event.data;
      if (file) {
        if (!pending.delete(path.resolve(file))) throw new Error('Unexpected test file.');
        if (!ok || counts.failed || counts.cancelled) throw new Error('Tests failed.');
        passed += counts.passed;
      } else {
        success = ok && counts.failed === 0 && counts.cancelled === 0;
      }
    }
  }

  // Node also reports a success for an empty file or process.exit(0).
  // Only a completed per-file summary proves actual tests were counted.
  if (!success || pending.size || !Number.isSafeInteger(passed) || passed <= 0) {
    throw new Error('Missing completed node:test results. Use Node.js with file summaries.');
  }
  console.log('Anton node:test: ' + passed + ' passed');
}

verify().catch((/** @type {unknown} */ error) => {
  console.error(error);
  process.exitCode = 1;
});
