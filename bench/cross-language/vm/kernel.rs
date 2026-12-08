#[repr(C)]
#[derive(Clone, Copy)]
pub struct Instruction { op: i64, arg: i64 }
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Node { op: i64, value: i64 }
#[repr(C)]
pub struct ResultState { registers: [i64; 8], memory: [i64; 128], steps: u64 }

#[unsafe(no_mangle)]
pub unsafe extern "C" fn vm_run(code: *const Instruction, length: usize, output: *mut ResultState) {
    let code = unsafe { std::slice::from_raw_parts(code, length) };
    let mut stack = [0i64; 1024];
    let mut locals = [0i64; 512];
    let mut memory = [0i64; 128];
    let mut returns = [0usize; 64];
    let (mut sp, mut depth, mut pc, mut steps) = (0usize, 0usize, 0usize, 0u64);
    macro_rules! pop { () => {{ assert!(sp > 0); sp -= 1; stack[sp] }} }
    macro_rules! push { ($v:expr) => {{ let value = $v; stack[sp] = value; sp += 1; }} }
    loop {
        let ins = code[pc]; pc += 1; steps += 1; assert!(steps <= 10_000_000);
        let arg = ins.arg as usize;
        match ins.op {
            0 => break,
            1 => push!(ins.arg),
            2 => { pop!(); },
            3 => { assert!(sp > 0); push!(stack[sp - 1]); },
            4 => { let y = pop!(); let x = pop!(); push!(y); push!(x); },
            5 => { let y = pop!(); let x = pop!(); push!(x + y); },
            6 => { let y = pop!(); let x = pop!(); push!(x - y); },
            7 => { let y = pop!(); let x = pop!(); push!(x * y); },
            8 => { let y = pop!(); let x = pop!(); push!(x / y); },
            9 => { let y = pop!(); let x = pop!(); push!(x % y); },
            10 => { let y = pop!(); let x = pop!(); push!(i64::from(x == y)); },
            11 => { let y = pop!(); let x = pop!(); push!(i64::from(x != y)); },
            12 => { let y = pop!(); let x = pop!(); push!(i64::from(x < y)); },
            13 => { let y = pop!(); let x = pop!(); push!(i64::from(x <= y)); },
            14 => { let y = pop!(); let x = pop!(); push!(i64::from(x > y)); },
            15 => { let y = pop!(); let x = pop!(); push!(i64::from(x >= y)); },
            16 => pc = arg,
            17 => { if pop!() == 0 { pc = arg; } },
            18 => { if pop!() != 0 { pc = arg; } },
            19 => { assert!(arg < 8); push!(locals[depth * 8 + arg]); },
            20 => { assert!(arg < 8); locals[depth * 8 + arg] = pop!(); },
            21 => { let x = pop!(); returns[depth] = pc; depth += 1; assert!(depth < 64); locals[depth * 8..depth * 8 + 8].fill(0); locals[depth * 8] = x; pc = arg; },
            22 => { assert!(depth > 0); depth -= 1; pc = returns[depth]; },
            23 => { let i = pop!() as usize; push!(memory[i]); },
            24 => { let x = pop!(); let i = pop!() as usize; memory[i] = x; },
            25 => { let y = pop!(); let x = pop!(); push!(x & y); },
            26 => { let y = pop!(); let x = pop!(); push!(x | y); },
            27 => { let y = pop!(); let x = pop!(); push!(x ^ y); },
            28 => { let y = pop!(); let x = pop!(); assert!(x >= 0 && (0..63).contains(&y)); push!(x << y); },
            29 => { let y = pop!(); let x = pop!(); assert!(x >= 0 && (0..63).contains(&y)); push!(x >> y); },
            30 => { let x = pop!(); push!(-x); },
            31 => {},
            _ => panic!("invalid opcode"),
        }
    }
    assert!(sp == 0 && depth == 0);
    let result = unsafe { &mut *output };
    result.registers.copy_from_slice(&locals[..8]);
    result.memory = memory;
    result.steps = steps;
}

fn eval(tree: &[Node], index: usize, visits: &mut u64) -> i64 {
    *visits += 1;
    let node = tree[index];
    if node.op == 0 { return node.value; }
    let x = eval(tree, 2 * index + 1, visits);
    let y = eval(tree, 2 * index + 2, visits);
    match node.op { 1 => x + y, 2 => x - y, 3 => x * y, _ => panic!("invalid node") }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ast_run(tree: *const Node, index: usize, visits: *mut u64) -> i64 {
    let tree = unsafe { std::slice::from_raw_parts(tree, 511) };
    eval(tree, index, unsafe { &mut *visits })
}
