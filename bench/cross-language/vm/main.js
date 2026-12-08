'use strict';
const fs = require('fs');

function run(code) {
  const stack = new Float64Array(1024), locals = new Float64Array(512), memory = new Float64Array(128), returns = new Int32Array(64);
  let sp = 0, depth = 0, pc = 0, steps = 0;
  const push = value => { stack[sp++] = value; };
  const pop = () => stack[--sp];
  while (true) {
    const [op, arg] = code[pc++];
    if (++steps > 10000000) throw Error('guest instruction limit');
    let x, y, value;
    switch (op) {
      case 0:
        if (depth !== 0 || sp !== 0) throw Error('unbalanced guest stack');
        return {registers: Array.from(locals.slice(0, 8)), memory: Array.from(memory), steps};
      case 1: push(arg); break;
      case 2: pop(); break;
      case 3: push(stack[sp - 1]); break;
      case 4: y=pop(); x=pop(); push(y); push(x); break;
      case 5: y=pop(); x=pop(); push(x+y); break;
      case 6: y=pop(); x=pop(); push(x-y); break;
      case 7: y=pop(); x=pop(); push(x*y); break;
      case 8: y=pop(); x=pop(); push(Math.trunc(x/y)); break;
      case 9: y=pop(); x=pop(); push(x%y); break;
      case 10: y=pop(); x=pop(); push(Number(x===y)); break;
      case 11: y=pop(); x=pop(); push(Number(x!==y)); break;
      case 12: y=pop(); x=pop(); push(Number(x<y)); break;
      case 13: y=pop(); x=pop(); push(Number(x<=y)); break;
      case 14: y=pop(); x=pop(); push(Number(x>y)); break;
      case 15: y=pop(); x=pop(); push(Number(x>=y)); break;
      case 16: pc=arg; break;
      case 17: if (pop()===0) pc=arg; break;
      case 18: if (pop()!==0) pc=arg; break;
      case 19: push(locals[depth*8+arg]); break;
      case 20: locals[depth*8+arg]=pop(); break;
      case 21: x=pop(); returns[depth++]=pc; locals.fill(0, depth*8, depth*8+8); locals[depth*8]=x; pc=arg; break;
      case 22: pc=returns[--depth]; break;
      case 23: x=pop(); push(memory[x]); break;
      case 24: value=pop(); x=pop(); memory[x]=value; break;
      case 25: y=pop(); x=pop(); push(x&y); break;
      case 26: y=pop(); x=pop(); push(x|y); break;
      case 27: y=pop(); x=pop(); push(x^y); break;
      case 28: y=pop(); x=pop(); push(x<<y); break;
      case 29: y=pop(); x=pop(); push(x>>y); break;
      case 30: push(-pop()); break;
      case 31: break;
      default: throw Error('invalid opcode');
    }
  }
}
function evaluate(tree, index, state) {
  state.visits++;
  const [op, value] = tree[index];
  if (op === 0) return value;
  const a = evaluate(tree, 2*index+1, state), b = evaluate(tree, 2*index+2, state);
  return op===1 ? a+b : op===2 ? a-b : a*b;
}
function main() {
  if (process.argv.length!==5) throw Error('usage: main.js PROGRAM WARMUP SAMPLES');
  const data=fs.readFileSync(process.argv[2], 'utf8').trim().split(/\s+/).map(Number);
  const count=data[0];
  if (!Number.isInteger(count) || count<1 || count>512 || data.length!==1+count*2) throw Error('bad fixture');
  const code=Array.from({length:count}, (_,i)=>[data[1+2*i],data[2+2*i]]);
  const warmup=Number(process.argv[3]), samples=Number(process.argv[4]);
  if (!Number.isInteger(warmup) || warmup<0 || !Number.isInteger(samples) || samples<1) throw Error('bad sample count');
  const tree=Array.from({length:511}, (_,i)=>i>=255 ? [0,i%7+1] : [i>=127 && i%3===2 ? 3 : i%2===0 ? 1 : 2,i]);
  const output=[];
  for (let i=0;i<warmup+samples;i++) {
    let start=process.hrtime.bigint(); const vm=run(code); const vm_ns=Number(process.hrtime.bigint()-start);
    const state={visits:0}; start=process.hrtime.bigint(); const ast=evaluate(tree,0,state); const ast_ns=Number(process.hrtime.bigint()-start);
    output.push({vm,ast,ast_visits:state.visits,vm_ns,ast_ns});
  }
  console.log(JSON.stringify(output));
}
main();
