'use strict';
// Node.js RegExp control: node control.js PATTERN INPUT prints LINES MATCHED LINESUM 0 NS.
const fs = require('fs');

function main() {
  const argv = process.argv.slice(2);
  if (argv.length !== 2) process.exit(2);
  let pattern, input;
  try {
    pattern = fs.readFileSync(argv[0]).toString('latin1');
    input = fs.readFileSync(argv[1]).toString('latin1');
  } catch (error) {
    process.exit(2);
  }
  const start = process.hrtime.bigint();
  const re = new RegExp(pattern);
  const n = input.length;
  let lines = 0, matched = 0, linesum = 0;
  let pos = 0;
  while (pos < n) {
    let end = input.indexOf('\n', pos);
    if (end < 0) end = n;
    ++lines;
    if (re.test(input.slice(pos, end))) { ++matched; linesum += lines; }
    pos = end + 1;
  }
  const elapsed = process.hrtime.bigint() - start;
  process.stdout.write(`${lines} ${matched} ${linesum} 0 ${elapsed}\n`);
}

main();
