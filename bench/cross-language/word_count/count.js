'use strict';
const fs = require('fs');
const { TextDecoder } = require('util');
const text = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(fs.readFileSync(process.argv[2]));
const separators = /[\u0009-\u000d\u0020\u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+/u;
const counts = new Map();
for (const word of text.split(separators)) if (word) counts.set(word, (counts.get(word) || 0) + 1);
const words = [...counts.keys()].map(word => [Buffer.from(word, 'utf8'), counts.get(word)]);
words.sort((a, b) => Buffer.compare(a[0], b[0]));
for (const [word, count] of words) {
    fs.writeSync(1, word);
    fs.writeSync(1, `\t${count}\n`);
}
