'use strict';

const fs = require('node:fs');
const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
const space = /[\u0009-\u000d\u0020\u0085\u00a0\u1680\u2000-\u200a\u2028\u2029\u202f\u205f\u3000]+/u;
const requestLine = /^([!#$%&'*+.\x60^_|~0-9A-Za-z-]+) (\/[!-~]*) HTTP\/1\.([01])(?![\s\S])/;
const header = /^([!#$%&'*+.\x60^_|~0-9A-Za-z-]+):([\t -~]*)(?![\s\S])/;

function words(data) {
    const counts = new Map();
    for (const word of decoder.decode(data).split(space)) {
        if (word) counts.set(word, (counts.get(word) ?? 0) + 1);
    }
    const keys = [...counts].map(([word, count]) => [Buffer.from(word), count]);
    keys.sort((a, b) => Buffer.compare(a[0], b[0]));
    return Buffer.concat(keys.flatMap(([word, count]) => [word, Buffer.from(`\t${count}\n`)]));
}

function request(data) {
    const lines = data.toString('latin1').split('\r\n');
    const start = requestLine.exec(lines[0]);
    if (!start || lines.length < 3 || lines.at(-1) !== '' || lines.at(-2) !== '') return 'I\n';
    let host = false;
    for (let i = 1; i < lines.length - 2; i++) {
        const match = header.exec(lines[i]);
        if (!match) return 'I\n';
        const name = match[1].toLowerCase();
        if (name === 'content-length' || name === 'transfer-encoding') return 'I\n';
        if (name === 'host') {
            if (host || !match[2].trim()) return 'I\n';
            host = true;
        }
    }
    if (start[3] === '1' && !host) return 'I\n';
    return `${start[1] === 'GET' ? 'G' : 'O'}\t${start[2]}\n`;
}

function http(data) {
    const output = [];
    for (let at = 0; at < data.length;) {
        if (data.length - at < 2) throw new RangeError('truncated frame length');
        const width = data.readUInt16LE(at);
        at += 2;
        if (width > data.length - at) throw new RangeError('truncated frame payload');
        output.push(width > 8192 ? 'L\n' : request(data.subarray(at, at + width)));
        at += width;
    }
    return Buffer.from(output.join(''), 'ascii');
}

const [operation, path, iterations] = process.argv.slice(2);
const data = fs.readFileSync(path);
const work = { words, http }[operation];
for (let i = 0; i < Number(iterations); i++) {
    const start = process.hrtime.bigint();
    let output;
    try {
        output = work(data);
    } catch (error) {
        if (error.code === 'ERR_ENCODING_INVALID_ENCODED_DATA' ||
            (error instanceof RangeError && error.message.startsWith('truncated frame'))) process.exit(3);
        throw error;
    }
    const elapsed = process.hrtime.bigint() - start;
    for (let done = 0; done < output.length;) done += fs.writeSync(1, output, done, output.length - done);
    fs.writeSync(2, `${elapsed}\n`);
}
