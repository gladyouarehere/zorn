'use strict';
const fs = require('fs');
const inspector = require('inspector');

class Parser {
  constructor(data, format) { this.data = data; this.format = format; this.pos = 0; }
  starts(s) { return this.data.startsWith(s, this.pos); }
  eat(s) { if (!this.starts(s)) throw Error('unexpected token'); this.pos += s.length; }
  ws() { while (this.pos < this.data.length && ' \t\r\n'.includes(this.data[this.pos])) this.pos++; }
  text() {
    const xml = this.format === 2;
    this.eat(xml ? '<string>' : '"');
    let result = '', begin = this.pos;
    for (;;) {
      if (this.pos === this.data.length) throw Error('unterminated string');
      const c = this.data[this.pos++];
      if ((xml && c === '<') || (!xml && c === '"')) {
        result += this.data.slice(begin, this.pos - 1);
        if (xml) { this.pos--; this.eat('</string>'); }
        return result;
      }
      if (xml && c === '&') {
        result += this.data.slice(begin, this.pos - 1);
        const entities = [['amp;', '&'], ['lt;', '<'], ['gt;', '>'], ['quot;', '"'], ['apos;', "'"]];
        const entry = entities.find(([name]) => this.starts(name));
        if (!entry) throw Error('entity');
        this.eat(entry[0]); result += entry[1]; begin = this.pos;
      } else if (!xml && c === '\\') {
        result += this.data.slice(begin, this.pos - 1);
        if (this.pos === this.data.length) throw Error('escape');
        const e = this.data[this.pos++];
        const escapes = {n: '\n', t: '\t', r: '\r', '"': '"', '\\': '\\'};
        if (!(e in escapes)) throw Error('escape');
        result += escapes[e]; begin = this.pos;
      } else {
        const code = c.charCodeAt(0);
        if (!(code >= 32 && code < 127) && !(xml && '\t\r\n'.includes(c))) throw Error('character');
      }
    }
  }
  value() {
    this.ws(); if (this.pos === this.data.length) throw Error('missing value');
    const xml = this.format === 2, sexp = this.format === 3;
    const open = xml ? '<array>' : sexp ? '(' : '[', close = xml ? '</array>' : sexp ? ')' : ']';
    if (!this.starts(open)) return this.text();
    this.eat(open); const result = [];
    for (;;) {
      const before = this.pos;
      this.ws(); if (this.starts(close)) { this.eat(close); return result; }
      if (result.length && sexp && before === this.pos) throw Error('missing separator');
      if (result.length && !xml && !sexp) this.eat(',');
      result.push(this.value());
    }
  }
  parse() {
    this.ws(); if (this.format === 0) { this.eat('value'); this.ws(); this.eat('='); }
    const root = this.value(); this.ws(); if (this.pos !== this.data.length) throw Error('trailing input');
    return root;
  }
}
function kernelParse(data, format) { return new Parser(data, format).parse(); }
function kernelSerialize(root, format) {
  const out = [];
  if (format === 0) out.push('value=');
  function value(node) {
    if (typeof node === 'string') {
      if (format === 2) out.push('<string>', node.replace(/[&<>]/g, c => ({'&': '&amp;', '<': '&lt;', '>': '&gt;'}[c])), '</string>');
      else out.push('"', node.replace(/["\\\n\t\r]/g, c => ({'"': '\\"', '\\': '\\\\', '\n': '\\n', '\t': '\\t', '\r': '\\r'}[c])), '"');
    } else {
      out.push(format === 2 ? '<array>' : format === 3 ? '(' : '[');
      node.forEach((child, i) => { if (i) out.push(format === 2 ? '' : format === 3 ? ' ' : ','); value(child); });
      out.push(format === 2 ? '</array>' : format === 3 ? ')' : ']');
    }
  }
  value(root); out.push('\n'); return Buffer.from(out.join(''), 'ascii');
}

const post = (s, method, params = {}) => new Promise((resolve, reject) => {
  s.post(method, params, (error, value) => error ? reject(error) : resolve(value));
});
function allocationCount(snapshot, target) {
  const infoFields = snapshot.snapshot.meta.trace_function_info_fields;
  const nodeFields = snapshot.snapshot.meta.trace_node_fields;
  const info = snapshot.trace_function_infos, strings = snapshot.strings;
  let count = 0; const stack = [[snapshot.trace_tree, false]];
  while (stack.length) {
    const [nodes, parent] = stack.pop();
    for (let i = 0; i < nodes.length; i += nodeFields.length) {
      const index = nodes[i + nodeFields.indexOf('function_info_index')] * infoFields.length;
      const name = strings[info[index + infoFields.indexOf('name')]];
      const source = strings[info[index + infoFields.indexOf('script_name')]];
      const inside = parent || (name === target && source.endsWith('/structured.js'));
      if (inside) count += nodes[i + nodeFields.indexOf('count')];
      stack.push([nodes[i + nodeFields.indexOf('children')], inside]);
    }
  }
  return count;
}
async function profile(target, fn) {
  const session = new inspector.Session(); session.connect(); const chunks = [];
  session.on('HeapProfiler.addHeapSnapshotChunk', m => chunks.push(m.params.chunk));
  try {
    await post(session, 'HeapProfiler.startTrackingHeapObjects', {trackAllocations: true});
    const result = fn();
    await post(session, 'HeapProfiler.takeHeapSnapshot', {reportProgress: false});
    return [result, allocationCount(JSON.parse(chunks.join('')), target)];
  } finally { session.disconnect(); }
}
async function main() {
  if (process.argv.length !== 6) throw Error('usage');
  const [path, which, output, ast] = process.argv.slice(2), format = Number(which);
  if (!Number.isInteger(format) || format < 0 || format > 3) throw Error('format');
  const bytes = fs.readFileSync(path);
  // Latin-1 preserves input bytes; the parser rejects non-ASCII characters.
  const data = bytes.toString('latin1');
  let start = process.hrtime.bigint(); const root = kernelParse(data, format);
  const parse_ns = Number(process.hrtime.bigint() - start);
  start = process.hrtime.bigint(); const result = kernelSerialize(root, format);
  const serialize_ns = Number(process.hrtime.bigint() - start);
  fs.writeFileSync(output, result); const astBytes = kernelSerialize(root, 3); fs.writeFileSync(ast, astBytes);
  let parse_allocations = null, serialize_allocations = null;
  if (process.env.STRUCT_PROFILE === '1') {
    const [other, pc] = await profile('kernelParse', () => kernelParse(data, format));
    if (!kernelSerialize(other, 3).equals(astBytes)) throw Error('profile parse differs');
    parse_allocations = pc;
    const [serial, sc] = await profile('kernelSerialize', () => kernelSerialize(root, format));
    if (!serial.equals(result)) throw Error('profile serialize differs');
    serialize_allocations = sc;
  }
  console.log(JSON.stringify({parse_ns, serialize_ns, parse_allocations, serialize_allocations}));
}
main().catch(e => { console.error(e); process.exitCode = 2; });
