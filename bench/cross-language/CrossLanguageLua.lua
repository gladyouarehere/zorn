-- Runtime-sized AWFY adapter for LuaJIT and PUC-Rio Lua.
-- Reuses the unmodified upstream benchmarks/Lua/ modules from the pinned checkout.
-- Derived matched sweep helpers are covered by AWFY-LICENSE.md.

local function parse_int(text)
    if type(text) ~= "string" or not text:match("^-?%d+$") then
        return nil
    end
    local value = tonumber(text)
    if not value or value ~= math.floor(value) then
        return nil
    end
    return value
end

local argc = #arg
local upstream = arg[1]
local name = arg[2]
local variant = arg[3]
local size = parse_int(arg[4])
local expected = parse_int(arg[5])
local max_warmup = parse_int(arg[6])
local samples = parse_int(arg[7])
local clock_so = arg[8]
local mode = arg[9]
local probe_size = parse_int(arg[10])
local probe_expected = parse_int(arg[11])

local size_limits = { sieve = 32 * 1024 * 1024, queens = 12, mandelbrot = 2800, permute = 11 }
local fixed_sizes = { queens = 8, permute = 6 }
local limit = size_limits[name]
local fixed_size = variant == "upstream" and fixed_sizes[name]

if (argc ~= 8 and argc ~= 9 and argc ~= 11) or
   (mode ~= nil and mode ~= "--verify-only" and mode ~= "--probe") or
   (mode == "--probe" and (argc ~= 11 or not probe_size or probe_size < 1 or probe_size > (limit or 0) or
                           not probe_expected or (fixed_size and probe_size ~= fixed_size))) or
   (mode ~= "--probe" and argc > 9) or
   not limit or (variant ~= "upstream" and variant ~= "matched") or
   not size or size < 1 or size > limit or
   not expected or not max_warmup or max_warmup < 1 or
   not samples or samples < 1 or
   (fixed_size and size ~= fixed_size) then
    error("invalid workload, size, oracle, or iteration count")
end

-- Exact 32-bit FNV-1a helpers compatible with both LuaJIT (5.1) and PUC-Rio Lua (5.3+).
local bxor32, imul32
local has_bit, bit = pcall(require, "bit")
if has_bit then
    bxor32 = function(a, b)
        local v = bit.bxor(a, b)
        if v < 0 then v = v + 4294967296 end
        return v
    end
    imul32 = function(a, b)
        local lo = a % 65536
        local hi = (a - lo) / 65536
        return ((lo * b) + ((hi * b) % 65536) * 65536) % 4294967296
    end
else
    bxor32 = assert(load("return function(a, b) return (a ~ b) & 0xffffffff end"))()
    imul32 = assert(load("return function(a, b) return (a * b) & 0xffffffff end"))()
end

-- Monotonic nanosecond timer: FFI clock_gettime on LuaJIT, C extension on PUC-Rio Lua.
local timed_call
if jit ~= nil then
    local ffi = require("ffi")
    ffi.cdef[[
        struct zorn_timespec { long tv_sec; long tv_nsec; };
        int clock_gettime(int clk_id, struct zorn_timespec *tp);
    ]]
    local ts = ffi.new("struct zorn_timespec[2]")
    local CLOCK_MONOTONIC = 1
    timed_call = function(fn, n)
        assert(ffi.C.clock_gettime(CLOCK_MONOTONIC, ts) == 0, "clock_gettime failed")
        local value, checksum = fn(n)
        assert(ffi.C.clock_gettime(CLOCK_MONOTONIC, ts + 1) == 0, "clock_gettime failed")
        local elapsed = tonumber(ts[1].tv_sec - ts[0].tv_sec) * 1000000000 +
                        tonumber(ts[1].tv_nsec - ts[0].tv_nsec)
        return value, checksum, elapsed
    end
else
    assert(clock_so and clock_so ~= "none", "PUC-Rio Lua requires zorn_lua_clock shared library")
    local loader, err = package.loadlib(clock_so, "luaopen_zorn_lua_clock")
    assert(loader, "failed to load Lua clock extension: " .. tostring(err))
    local monotonic_ns = loader()
    timed_call = function(fn, n)
        local start = monotonic_ns()
        local value, checksum = fn(n)
        local elapsed = monotonic_ns() - start
        return value, checksum, elapsed
    end
end

package.path = upstream .. "/?.lua;" .. package.path

local function board_checksum_1based(board, n)
    if type(board) ~= "table" then
        error("invalid queen board")
    end
    local checksum = 0
    local cols, maxs, mins = {}, {}, {}
    for row = 1, n do
        local col = board[row]
        if type(col) ~= "number" or col ~= math.floor(col) or col < 1 or col > n then
            error("invalid queen board")
        end
        local mx = row + col
        local mn = row - col + n
        if cols[col] or maxs[mx] or mins[mn] then
            error("invalid queen board")
        end
        cols[col] = true
        maxs[mx] = true
        mins[mn] = true
        checksum = checksum + row * col
    end
    return checksum
end

local function matched_queens(n)
    local checksum = 0
    for _ = 1, 10 do
        local rows, maxs, mins, queens_board = {}, {}, {}, {}
        for i = 1, n do
            rows[i] = true
            queens_board[i] = -1
        end
        for i = 1, 2 * n do
            maxs[i] = true
            mins[i] = true
        end
        local function place(col)
            for row = 1, n do
                local mx = col + row
                local mn = col - row + n
                if rows[row] and maxs[mx] and mins[mn] then
                    queens_board[row] = col
                    rows[row] = false
                    maxs[mx] = false
                    mins[mn] = false
                    if col == n or place(col + 1) then
                        return true
                    end
                    rows[row] = true
                    maxs[mx] = true
                    mins[mn] = true
                end
            end
            return false
        end
        if not place(1) then
            return 0, checksum
        end
        checksum = checksum + board_checksum_1based(queens_board, n)
    end
    return 1, checksum
end

local workload = require(name)
local mandelbrot_fn
local upstream_board_sum = 0
local boards_verified = 0

if name == "queens" and variant == "upstream" then
    local orig_queens = workload.queens
    workload.queens = function(self)
        local solved = orig_queens(self)
        if solved == true then
            upstream_board_sum = upstream_board_sum + board_checksum_1based(self.queen_rows, 8)
            boards_verified = boards_verified + 1
        end
        return solved
    end
elseif name == "mandelbrot" then
    if _VERSION < "Lua 5.3" then
        mandelbrot_fn = require("mandelbrot-fn")
    else
        mandelbrot_fn = require("mandelbrot-fn-53")
    end
end

local function kernel(n)
    if name == "sieve" then
        local flags = {}
        for i = 1, n do
            flags[i] = true
        end
        local value = workload.sieve(flags, n)
        return value, value
    elseif name == "mandelbrot" then
        local value = mandelbrot_fn(n)
        return value, value
    elseif name == "permute" then
        local value
        local offset = variant == "upstream" and 0 or 1
        if variant == "upstream" then
            value = workload:benchmark()
        else
            workload.count, workload.v = 0, {}
            for i = 1, n do
                workload.v[i] = i - 1
            end
            workload:permute(n)
            value = workload.count
        end
        assert(#workload.v == n, "Permute did not restore its array")
        for i = 1, n do
            assert(workload.v[i] == offset * (i - 1), "Permute did not restore its array")
        end
        return value, value
    elseif variant == "upstream" then
        upstream_board_sum = 0
        boards_verified = 0
        local solved = workload:benchmark()
        local value = solved == true and boards_verified == 10 and 1 or 0
        return value, upstream_board_sum
    else
        return matched_queens(n)
    end
end

local sink = 2166136261

local function check(value, checksum, oracle, input)
    if value ~= oracle then
        error(string.format("oracle mismatch: expected %s, got %s", tostring(oracle), tostring(value)))
    end
    sink = bxor32(imul32(bxor32(sink, checksum), 16777619), input)
end

local function timed()
    local value, checksum, elapsed = timed_call(kernel, size)
    check(value, checksum, expected, size)
    return elapsed
end

local function stable(times)
    local count = #times
    if count < 150 or count % 50 ~= 0 then
        return false
    end
    local min_med, max_med = nil, nil
    for start_idx = count - 149, count, 50 do
        local win = {}
        for j = 0, 49 do
            win[j + 1] = times[start_idx + j]
        end
        table.sort(win)
        local med = (win[25] + win[26]) / 2
        if not min_med or med < min_med then min_med = med end
        if not max_med or med > max_med then max_med = med end
    end
    return max_med <= min_med * 1.10
end

local function fmt_int(n)
    if math.type and math.type(n) == "integer" then
        return string.format("%d", n)
    end
    return string.format("%.0f", n)
end

local function fmt_int_array(arr)
    local parts = {}
    for i = 1, #arr do
        parts[i] = fmt_int(arr[i])
    end
    return "[" .. table.concat(parts, ",") .. "]"
end

local function json_quote(s)
    local escaped = tostring(s):gsub('[\\"%c]', function(c)
        if c == "\\" then return "\\\\" end
        if c == '"' then return '\\"' end
        if c == "\n" then return "\\n" end
        if c == "\r" then return "\\r" end
        if c == "\t" then return "\\t" end
        return string.format("\\u%04x", string.byte(c))
    end)
    return '"' .. escaped .. '"'
end

if mode == "--verify-only" then
    local value, checksum = kernel(size)
    check(value, checksum, expected, size)
    io.stdout:write(string.format('{"result":%s,"sink":%s}\n', fmt_int(value), fmt_int(sink)))
    io.stdout:flush()
else
    local first = timed()
    io.stdout:write(string.format('{"result":%s,"first_ns":%s}\n', fmt_int(expected), fmt_int(first)))
    io.stdout:flush()

    local warmup = { first }
    local reached = false
    while #warmup < max_warmup and not reached do
        warmup[#warmup + 1] = timed()
        reached = stable(warmup)
    end

    local pre_val, pre_sum = kernel(size)
    check(pre_val, pre_sum, expected, size)

    local steady = {}
    for i = 1, samples do
        steady[i] = timed()
    end

    local last_val, last_sum = kernel(size)
    check(last_val, last_sum, expected, size)

    local probe_json = "null"
    if mode == "--probe" then
        local p_val, p_sum = kernel(probe_size)
        local prev_sink = sink
        check(p_val, p_sum, probe_expected, probe_size)
        probe_json = string.format(
            '{"size":%s,"result":%s,"checksum":%s,"previous_sink":%s,"sink":%s}',
            fmt_int(probe_size), fmt_int(p_val), fmt_int(p_sum), fmt_int(prev_sink), fmt_int(sink)
        )
    end

    local engine = jit ~= nil and "LuaJIT" or "Lua"
    local version = jit ~= nil and jit.version or _VERSION
    local jit_enabled = jit ~= nil and (jit.status() and true or false) or false
    local jit_arch = jit ~= nil and json_quote(jit.arch) or "null"

    io.stdout:write(string.format(
        '{"result_final":%s,"warmup_ns":%s,"warmup_stable":%s,"steady_ns":%s,"sink":%s,"probe":%s,' ..
        '"runtime":{"engine":%s,"version":%s,"lua_version":%s,"jit_enabled":%s,"jit_arch":%s}}\n',
        fmt_int(last_val),
        fmt_int_array(warmup),
        reached and "true" or "false",
        fmt_int_array(steady),
        fmt_int(sink),
        probe_json,
        json_quote(engine),
        json_quote(version),
        json_quote(_VERSION),
        jit_enabled and "true" or "false",
        jit_arch
    ))
    io.stdout:flush()
end
