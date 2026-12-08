local ffi = require('ffi')
local bit = require('bit')
ffi.cdef[[typedef long time_t; struct timespec { time_t tv_sec; long tv_nsec; }; int clock_gettime(int, struct timespec *);]]
local clock = ffi.new('struct timespec[1]')
local function now()
    assert(ffi.C.clock_gettime(1, clock) == 0)
    return tonumber(clock[0].tv_sec) * 1000000000 + tonumber(clock[0].tv_nsec)
end
local function trunc(x) return x < 0 and math.ceil(x) or math.floor(x) end

local function run(code)
    local stack, memory, locals, returns = {}, {}, {}, {}
    for i=0,127 do memory[i]=0 end
    for i=0,511 do locals[i]=0 end
    local sp, depth, pc, steps = 0, 0, 0, 0
    local function push(x) stack[sp]=x; sp=sp+1 end
    local function pop() sp=sp-1; assert(sp>=0); return stack[sp] end
    while true do
        local ins=assert(code[pc]); local op, arg=ins[1],ins[2]
        pc=pc+1; steps=steps+1; assert(steps<=10000000)
        if op==0 then break
        elseif op==1 then push(arg)
        elseif op==2 then pop()
        elseif op==3 then push(stack[sp-1])
        elseif op==4 then local y,x=pop(),pop(); push(y); push(x)
        elseif op==5 then local y,x=pop(),pop(); push(x+y)
        elseif op==6 then local y,x=pop(),pop(); push(x-y)
        elseif op==7 then local y,x=pop(),pop(); push(x*y)
        elseif op==8 then local y,x=pop(),pop(); push(trunc(x/y))
        elseif op==9 then local y,x=pop(),pop(); push(x-trunc(x/y)*y)
        elseif op==10 then local y,x=pop(),pop(); push(x==y and 1 or 0)
        elseif op==11 then local y,x=pop(),pop(); push(x~=y and 1 or 0)
        elseif op==12 then local y,x=pop(),pop(); push(x<y and 1 or 0)
        elseif op==13 then local y,x=pop(),pop(); push(x<=y and 1 or 0)
        elseif op==14 then local y,x=pop(),pop(); push(x>y and 1 or 0)
        elseif op==15 then local y,x=pop(),pop(); push(x>=y and 1 or 0)
        elseif op==16 then pc=arg
        elseif op==17 then if pop()==0 then pc=arg end
        elseif op==18 then if pop()~=0 then pc=arg end
        elseif op==19 then push(locals[depth*8+arg])
        elseif op==20 then locals[depth*8+arg]=pop()
        elseif op==21 then
            local x=pop(); returns[depth]=pc; depth=depth+1
            for i=0,7 do locals[depth*8+i]=0 end
            locals[depth*8]=x; pc=arg
        elseif op==22 then depth=depth-1; pc=returns[depth]
        elseif op==23 then local i=pop(); push(memory[i])
        elseif op==24 then local x,i=pop(),pop(); memory[i]=x
        elseif op==25 then local y,x=pop(),pop(); push(bit.band(x,y))
        elseif op==26 then local y,x=pop(),pop(); push(bit.bor(x,y))
        elseif op==27 then local y,x=pop(),pop(); push(bit.bxor(x,y))
        elseif op==28 then local y,x=pop(),pop(); push(bit.lshift(x,y))
        elseif op==29 then local y,x=pop(),pop(); push(bit.arshift(x,y))
        elseif op==30 then push(-pop())
        elseif op~=31 then error('invalid opcode') end
    end
    assert(sp==0 and depth==0)
    return locals,memory,steps
end
local function evaluate(tree,index,counter)
    counter[1]=counter[1]+1
    local node=tree[index]; local op=node[1]
    if op==0 then return node[2] end
    local a=evaluate(tree,2*index+1,counter)
    local b=evaluate(tree,2*index+2,counter)
    if op==1 then return a+b elseif op==2 then return a-b else return a*b end
end
local function json_array(array,count)
    local t={}; for i=0,count-1 do t[#t+1]=tostring(array[i]) end
    return '['..table.concat(t,',')..']'
end
assert(#arg==3, 'usage: main.lua PROGRAM WARMUP SAMPLES')
local file=assert(io.open(arg[1], 'r')); local data=file:read('*a'); assert(file:close())
local numbers={}; for n in data:gmatch('%-?%d+') do numbers[#numbers+1]=tonumber(n) end
local count=numbers[1]; assert(count>0 and count<=512 and #numbers==1+2*count)
local code={}; for i=0,count-1 do code[i]={numbers[2+2*i],numbers[3+2*i]} end
local warmup,samples=tonumber(arg[2]),tonumber(arg[3]); assert(warmup>=0 and samples>0)
local tree={}
for i=0,510 do
    if i>=255 then tree[i]={0,i%7+1}
    elseif i>=127 and i%3==2 then tree[i]={3,i}
    elseif i%2==0 then tree[i]={1,i}
    else tree[i]={2,i} end
end
local results={}
for i=1,warmup+samples do
    local start=now(); local registers,memory,steps=run(code); local vm_ns=now()-start
    local counter={0}; start=now(); local ast=evaluate(tree,0,counter); local ast_ns=now()-start
    results[#results+1]='{"vm":{"registers":'..json_array(registers,8)..',"memory":'..json_array(memory,128)..',"steps":'..steps..'},"ast":'..ast..',"ast_visits":'..counter[1]..',"vm_ns":'..vm_ns..',"ast_ns":'..ast_ns..'}'
end
print('['..table.concat(results,',')..']')
