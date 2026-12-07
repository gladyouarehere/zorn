-- Matched single-threaded Benchmarks Game kernels and timing adapter (LuaJIT).
local ffi = require('ffi')
ffi.cdef[[struct timespec { long tv_sec; long tv_nsec; }; int clock_gettime(int, struct timespec *);]]
local clock = ffi.new('struct timespec[1]')
local function now()
    assert(ffi.C.clock_gettime(1, clock) == 0)
    return tonumber(clock[0].tv_sec) * 1000000000 + tonumber(clock[0].tv_nsec)
end
local function fannkuch(n)
    local perm, work, count = {}, {}, {}
    for i = 0, n-1 do perm[i] = i; count[i] = 0 end
    local r, maximum, sum, positive = n, 0, 0, true
    while true do
        while r > 1 do count[r-1] = r; r = r-1 end
        for i = 0, n-1 do work[i] = perm[i] end
        local flips = 0
        while work[0] ~= 0 do
            local l, h = 0, work[0]
            while l < h do
                work[l], work[h] = work[h], work[l]
                l, h = l+1, h-1
            end
            flips = flips+1
        end
        if flips > maximum then maximum = flips end
        if positive then sum = sum+flips else sum = sum-flips end
        while true do
            if r == n then return (sum+1)*128+maximum end
            local first = perm[0]
            for i = 0, r-1 do perm[i] = perm[i+1] end
            perm[r] = first
            count[r] = count[r]-1
            if count[r] ~= 0 then break end
            r = r+1
        end
        positive = not positive
    end
end
local function product(src, dst, n, transpose)
    for i = 0, n-1 do
        local sum = 0
        for j = 0, n-1 do
            local k = i+j
            local d = k*(k+1)/2 + (transpose and j or i) + 1
            sum = sum + src[j] / d
        end
        dst[i] = sum
    end
end
local function spectral(n)
    local u, v, tmp = {}, {}, {}
    for i = 0, n-1 do u[i] = 1 end
    for _ = 1, 10 do
        product(u,tmp,n,false); product(tmp,v,n,true); product(v,tmp,n,false); product(tmp,u,n,true)
    end
    local uv, vv = 0, 0
    for i = 0, n-1 do uv = uv+u[i]*v[i]; vv = vv+v[i]*v[i] end
    return math.floor(math.sqrt(uv/vv)*1e9+0.5)
end
local name, n, expected, warmup, samples = arg[1], tonumber(arg[2]), tonumber(arg[3]), tonumber(arg[4]), tonumber(arg[5])
assert(n and ((name == 'fannkuch' and n >= 1 and n <= 12) or
              (name == 'spectral' and n >= 1 and n <= 5500)), 'invalid workload/size')
assert(warmup and warmup >= 0 and samples and samples >= 1, 'invalid counts')
local result, times = 0, {}
for i = -warmup, samples-1 do
    local start = now()
    result = (name == 'fannkuch' and fannkuch or spectral)(n)
    local elapsed = now()-start
    assert(result == expected, 'oracle mismatch: got '..result..' expected '..expected)
    if i >= 0 then times[#times+1] = string.format('%.0f', elapsed) end
end
io.write(string.format('{"result":%.0f,"ns_per_step":[%s]}\n', result, table.concat(times, ',')))
