-- LuaJIT's FFI arrays are byte storage only; algorithms below are Lua code.
local ffi = require('ffi')
local bit = require('bit')
ffi.cdef[[struct timespec { long tv_sec; long tv_nsec; }; int clock_gettime(int, struct timespec *);]]
local band, bor, bxor, bnot = bit.band, bit.bor, bit.bxor, bit.bnot
local rshift, lshift, ror, tobit = bit.rshift, bit.lshift, bit.ror, bit.tobit

local K = {
    0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,
    0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
    0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,
    0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
    0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,
    0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
    0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,
    0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2,
}
for i = 1, 64 do K[i] = tobit(K[i]) end

local function sha256(data, n)
    local h = {tobit(0x6a09e667), tobit(0xbb67ae85), tobit(0x3c6ef372), tobit(0xa54ff53a),
               tobit(0x510e527f), tobit(0x9b05688c), tobit(0x1f83d9ab), tobit(0x5be0cd19)}
    local total = math.floor((n + 72) / 64) * 64
    local bits = n * 8
    for block = 0, total - 1, 64 do
        local w = {}
        for i = 0, 15 do
            local word = 0
            for j = 0, 3 do
                local p = block + i * 4 + j
                local v = 0
                if p < n then v = data[p]
                elseif p == n then v = 128
                elseif p >= total - 8 then v = math.floor(bits / 2^((total - 1 - p) * 8)) % 256 end
                word = bor(lshift(word, 8), v)
            end
            w[i] = word
        end
        for i = 16, 63 do
            local x, y = w[i-15], w[i-2]
            w[i] = tobit(w[i-16] + bxor(ror(x,7), ror(x,18), rshift(x,3)) + w[i-7] +
                         bxor(ror(y,17), ror(y,19), rshift(y,10)))
        end
        local a, b, c, d, e, f, g, z = unpack(h)
        for i = 0, 63 do
            local t1 = tobit(z + bxor(ror(e,6), ror(e,11), ror(e,25)) +
                             bxor(band(e,f), band(bnot(e),g)) + K[i+1] + w[i])
            local t2 = tobit(bxor(ror(a,2), ror(a,13), ror(a,22)) +
                             bxor(band(a,b), band(a,c), band(b,c)))
            z = g; g = f; f = e; e = tobit(d + t1)
            d = c; c = b; b = a; a = tobit(t1 + t2)
        end
        local values = {a,b,c,d,e,f,g,z}
        for i = 1, 8 do h[i] = tobit(h[i] + values[i]) end
    end
    return h
end

local function crc32(data, n)
    local table32 = {}
    for i = 0, 255 do
        local c = i
        for _ = 1, 8 do c = bxor(rshift(c,1), band(c,1) ~= 0 and 0xedb88320 or 0) end
        table32[i] = c
    end
    local c = tobit(0xffffffff)
    for i = 0, n-1 do c = bxor(table32[band(bxor(c,data[i]),255)], rshift(c,8)) end
    return bxor(c, 0xffffffff)
end

local function fnv1a(data, n)
    local h = tobit(2166136261)
    for i = 0, n-1 do
        h = bxor(h, data[i])
        -- 16777619 = 2^24 + 2^8 + 2^7 + 2^4 + 2 + 1; this avoids
        -- losing low bits by multiplying two large Lua doubles.
        h = tobit(lshift(h,24) + lshift(h,8) + lshift(h,7) + lshift(h,4) + lshift(h,1) + h)
    end
    return h
end

local function ext(out, o, n)
    while n >= 255 do out[o] = 255; o = o + 1; n = n - 255 end
    out[o] = n
    return o + 1
end

local function compress(data, n, out)
    local anchor, pos, o = 0, 0, 0
    local table32 = ffi.new('uint32_t[4096]')
    while pos + 12 <= n do
        local word = bor(data[pos], lshift(data[pos+1],8), lshift(data[pos+2],16), lshift(data[pos+3],24))
        local lo, hi = band(word,65535), rshift(word,16)
        local product = tobit(lo * 0x79b1 + lshift(band(lo * 0x9e37 + hi * 0x79b1,65535),16))
        local slot = rshift(product,20)
        local previous = table32[slot]
        table32[slot] = pos + 1
        if previous == 0 then
            pos = pos + 1
        else
            local candidate = previous - 1
            local offset = pos - candidate
            if offset > 65535 or data[candidate] ~= data[pos] or data[candidate+1] ~= data[pos+1] or
               data[candidate+2] ~= data[pos+2] or data[candidate+3] ~= data[pos+3] then
                pos = pos + 1
            else
                local start, len = pos, 4
                while pos + len < n - 5 and data[candidate+len] == data[pos+len] do len = len + 1 end
                pos = pos + len
                local lit, extra = start - anchor, len - 4
                out[o] = math.min(lit,15) * 16 + math.min(extra,15); o = o + 1
                if lit >= 15 then o = ext(out,o,lit-15) end
                for i = anchor, start-1 do out[o] = data[i]; o = o + 1 end
                out[o] = band(offset,255); out[o+1] = rshift(offset,8); o = o + 2
                if extra >= 15 then o = ext(out,o,extra-15) end
                anchor = pos
            end
        end
    end
    local lit = n - anchor
    out[o] = math.min(lit,15) * 16; o = o + 1
    if lit >= 15 then o = ext(out,o,lit-15) end
    for i = anchor, n-1 do out[o] = data[i]; o = o + 1 end
    return o
end

local function decompress(data, n, out, capacity)
    local p, o = 0, 0
    while p < n do
        local token = data[p]; p = p + 1
        local lit = rshift(token,4)
        if lit == 15 then
            local x
            repeat
                if p == n then return -1 end
                x = data[p]; p = p + 1; lit = lit + x
            until x ~= 255
        end
        if lit > n-p or lit > capacity-o then return -1 end
        for _ = 1, lit do out[o] = data[p]; o = o + 1; p = p + 1 end
        if p == n then return o end
        if n-p < 2 then return -1 end
        local offset = data[p] + data[p+1] * 256; p = p + 2
        if offset == 0 or offset > o then return -1 end
        local len = band(token,15) + 4
        if len == 19 then
            local x
            repeat
                if p == n then return -1 end
                x = data[p]; p = p + 1; len = len + x
            until x ~= 255
        end
        if len > capacity-o then return -1 end
        for _ = 1, len do out[o] = out[o-offset]; o = o + 1 end
    end
    return o
end

local function hex(n)
    if n < 0 then n = n + 4294967296 end
    return string.format('%08x', n)
end

local function now()
    local t = ffi.new('struct timespec[1]')
    assert(ffi.C.clock_gettime(1,t) == 0)
    return tonumber(t[0].tv_sec) * 1000000000 + tonumber(t[0].tv_nsec)
end

if #arg ~= 5 and #arg ~= 6 then os.exit(2) end
local file = assert(io.open(arg[1], 'rb'))
local raw = file:read('*a'); file:close()
local n = #raw
local data = ffi.new('uint8_t[?]', math.max(n,1)); ffi.copy(data,raw,n)
local comp = ffi.new('uint8_t[?]', n*2+64)
local out = ffi.new('uint8_t[?]', math.max(n,1))
local op, warm, samples = tonumber(arg[2]), tonumber(arg[3]), tonumber(arg[4])
assert(op >= 0 and op <= 3 and warm >= 0 and samples > 0)
local times, digest, clen = {}, '', 0
for i = 1, warm + samples do
    local start = now()
    local h, olen = {}, 0
    if op == 0 then h = sha256(data,n)
    elseif op == 1 then h[1] = crc32(data,n)
    elseif op == 2 then h[1] = fnv1a(data,n)
    else clen = compress(data,n,comp); olen = decompress(comp,clen,out,n) end
    local elapsed = now() - start
    if op == 3 then
        assert(olen == n and ffi.string(out,n) == raw, 'roundtrip mismatch')
    else
        local parts = {}
        for j = 1, (op == 0 and 8 or 1) do parts[j] = hex(h[j]) end
        digest = table.concat(parts)
        assert(digest == arg[5], 'digest mismatch ' .. digest)
    end
    if i > warm then times[#times+1] = string.format('%.0f', elapsed) end
end
if op == 3 and #arg == 6 then
    local output = assert(io.open(arg[6], 'wb'))
    output:write(ffi.string(comp,clen)); output:close()
end
print('{"digest":"' .. digest .. '","ns_per_step":[' .. table.concat(times,',') .. ']}')
