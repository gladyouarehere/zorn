local ffi = require("ffi")
ffi.cdef[[
struct timespec { long tv_sec; long tv_nsec; };
int clock_gettime(int clockid, struct timespec *tp);
]]
local timestamp = ffi.new("struct timespec[1]")
local function nanos()
    assert(ffi.C.clock_gettime(1, timestamp) == 0)
    return timestamp[0].tv_sec * 1000000000LL + timestamp[0].tv_nsec
end

local function whitespace(c)
    return (c >= 9 and c <= 13) or c == 32 or c == 0x85 or c == 0xa0 or c == 0x1680
        or (c >= 0x2000 and c <= 0x200a) or c == 0x2028 or c == 0x2029 or c == 0x202f
        or c == 0x205f or c == 0x3000
end

local function decode(data, at)
    local lead = data:byte(at)
    if lead < 128 then return lead, 1 end
    local width, scalar, minimum
    if lead >= 0xc2 and lead <= 0xdf then
        width, scalar, minimum = 2, lead - 0xc0, 0x80
    elseif lead >= 0xe0 and lead <= 0xef then
        width, scalar, minimum = 3, lead - 0xe0, 0x800
    elseif lead >= 0xf0 and lead <= 0xf4 then
        width, scalar, minimum = 4, lead - 0xf0, 0x10000
    else
        return nil
    end
    if #data - at + 1 < width then return nil end
    for i = at + 1, at + width - 1 do
        local c = data:byte(i)
        if c < 0x80 or c > 0xbf then return nil end
        scalar = scalar * 64 + c - 0x80
    end
    if scalar < minimum or scalar > 0x10ffff or (scalar >= 0xd800 and scalar <= 0xdfff) then
        return nil
    end
    return scalar, width
end

local function words(data)
    local counts, start, at = {}, 1, 1
    local function add(last)
        if start <= last then
            local word = data:sub(start, last)
            counts[word] = (counts[word] or 0) + 1
        end
    end
    while at <= #data do
        local scalar, width = decode(data, at)
        if not scalar then return nil end
        if whitespace(scalar) then
            add(at - 1)
            start = at + width
        end
        at = at + width
    end
    add(at - 1)
    local keys, out = {}, {}
    for word in pairs(counts) do keys[#keys + 1] = word end
    table.sort(keys)
    for i, word in ipairs(keys) do out[i] = word .. "\t" .. counts[word] .. "\n" end
    return table.concat(out)
end

local token = "[!#$%%&'*+.^_`|~0-9A-Za-z%-]+"
local function request(data)
    local first, following = data:find("\r\n", 1, true)
    if not first then return "I\n" end
    local method, target, version = data:sub(1, first - 1):match(
        "^(" .. token .. ") (/[!-~]*) HTTP/1%.([01])$")
    if not method then return "I\n" end
    local host, at = false, following + 1
    while true do
        local last, finish = data:find("\r\n", at, true)
        if not last then return "I\n" end
        if last == at then
            if finish ~= #data or (version == "1" and not host) then return "I\n" end
            return (method == "GET" and "G\t" or "O\t") .. target .. "\n"
        end
        local name, value = data:sub(at, last - 1):match("^(" .. token .. "):([\t -~]*)$")
        if not name then return "I\n" end
        name = name:lower()
        if name == "content-length" or name == "transfer-encoding" then return "I\n" end
        if name == "host" then
            if host or not value:find("[^ \t]") then return "I\n" end
            host = true
        end
        at = finish + 1
    end
end

local function http(data)
    local out, at = {}, 1
    while at <= #data do
        if #data - at < 1 then return nil end
        local low, high = data:byte(at, at + 1)
        local width = low + 256 * high
        at = at + 2
        if width > #data - at + 1 then return nil end
        out[#out + 1] = width > 8192 and "L\n" or request(data:sub(at, at + width - 1))
        at = at + width
    end
    return table.concat(out)
end

local input = assert(io.open(arg[2], "rb"))
local data = assert(input:read("*a"))
assert(input:close())
local work = assert(({words = words, http = http})[arg[1]])
for _ = 1, assert(tonumber(arg[3])) do
    local start = nanos()
    local out = work(data)
    local elapsed = tonumber(nanos() - start)
    if not out then os.exit(3) end
    assert(io.stdout:write(out))
    assert(io.stderr:write(string.format("%.0f\n", elapsed)))
end
assert(io.stdout:flush())
