# frozen_string_literal: true

# Runtime-sized AWFY adapter for Ruby (CRuby with and without --yjit).
# Reuses the unmodified upstream benchmarks/Ruby/ files from the pinned checkout.
# Derived matched sweep helpers are covered by AWFY-LICENSE.md.

require 'json'

SIZE_LIMITS = { 'sieve' => 32 * 1024 * 1024, 'queens' => 12, 'mandelbrot' => 2800, 'permute' => 11 }.freeze
FIXED_UPSTREAM_SIZES = { 'queens' => 8, 'permute' => 6 }.freeze

def parse_int(text)
  return nil unless text.is_a?(String) && /\A-?\d+\z/.match?(text)

  text.to_i
end

def board_checksum(board, n)
  raise 'invalid queen board' unless board.is_a?(Array) && board.length == n

  checksum = 0
  columns = 0
  maxs = 0
  mins = 0
  row = 0
  while row < n
    col = board[row]
    raise 'invalid queen board' unless col.is_a?(Integer) && col >= 0 && col < n

    col_bit = 1 << col
    max_bit = 1 << (row + col)
    min_bit = 1 << (row + n - 1 - col)
    raise 'invalid queen board' if (columns & col_bit) != 0 || (maxs & max_bit) != 0 || (mins & min_bit) != 0

    columns |= col_bit
    maxs |= max_bit
    mins |= min_bit
    checksum += (row + 1) * (col + 1)
    row += 1
  end
  checksum
end

class MatchedBoard
  def initialize(n)
    @n = n
    @rows = Array.new(n, true)
    @maxs = Array.new(n * 2, true)
    @mins = Array.new(n * 2, true)
    @queens = Array.new(n, -1)
  end

  attr_reader :queens

  def place(col)
    n = @n
    row = 0
    while row < n
      mx = col + row
      mn = col + n - 1 - row
      if @rows[row] && @maxs[mx] && @mins[mn]
        @queens[row] = col
        @rows[row] = @maxs[mx] = @mins[mn] = false
        return true if col + 1 == n || place(col + 1)

        @rows[row] = @maxs[mx] = @mins[mn] = true
      end
      row += 1
    end
    false
  end
end

def matched_queens(n)
  checksum = 0
  10.times do
    board = MatchedBoard.new(n)
    return [0, checksum] unless board.place(0)

    checksum += board_checksum(board.queens, n)
  end
  [1, checksum]
end

def stable?(times)
  count = times.length
  return false if count < 150 || (count % 50) != 0

  medians = []
  idx = count - 150
  while idx < count
    window = times[idx, 50].sort
    medians << ((window[24] + window[25]) / 2.0)
    idx += 50
  end
  medians.max <= medians.min * 1.10
end

argc = ARGV.length
upstream, name, variant, size_text, expected_text, warmup_text, samples_text, mode,
  probe_size_text, probe_expected_text = ARGV

limit = SIZE_LIMITS[name]
fixed_size = FIXED_UPSTREAM_SIZES[name] if variant == 'upstream'
size = parse_int(size_text)
expected = parse_int(expected_text)
max_warmup = parse_int(warmup_text)
samples = parse_int(samples_text)
probe_size = parse_int(probe_size_text)
probe_expected = parse_int(probe_expected_text)

valid_mode = mode.nil? || mode == '--verify-only' || mode == '--probe'
valid_probe = if mode == '--probe'
                argc == 10 && !probe_size.nil? && probe_size >= 1 && probe_size <= (limit || 0) &&
                  !probe_expected.nil? && (fixed_size.nil? || probe_size == fixed_size)
              else
                argc <= 8
              end

if ![7, 8, 10].include?(argc) || !valid_mode || !valid_probe || limit.nil? ||
   !%w[upstream matched].include?(variant) || size.nil? || size < 1 || size > limit ||
   expected.nil? || max_warmup.nil? || max_warmup < 1 || samples.nil? || samples < 1 ||
   (fixed_size && size != fixed_size)
  raise 'invalid workload, size, oracle, or iteration count'
end

require File.join(upstream, "#{name}.rb")

workload = case name
           when 'sieve' then Sieve.new
           when 'queens' then Queens.new
           when 'mandelbrot' then Mandelbrot.new
           when 'permute' then Permute.new
           end

upstream_board_sum = 0
boards_verified = 0
if name == 'queens' && variant == 'upstream'
  workload.define_singleton_method(:queens) do
    solved = super()
    if solved == true
      upstream_board_sum += board_checksum(instance_variable_get(:@queen_rows), 8)
      boards_verified += 1
    end
    solved
  end
end

kernel = lambda do |n|
  case name
  when 'sieve'
    value = workload.sieve(Array.new(n, true), n)
    [value, value]
  when 'mandelbrot'
    value = workload.mandelbrot(n)
    [value, value]
  when 'permute'
    if variant == 'upstream'
      value = workload.benchmark
      original = Array.new(n, 0)
    else
      original = (0...n).to_a
      workload.instance_variable_set(:@count, 0)
      workload.instance_variable_set(:@v, original.dup)
      workload.permute(n)
      value = workload.instance_variable_get(:@count)
    end
    raise 'Permute did not restore its array' unless workload.instance_variable_get(:@v) == original

    [value, value]
  else
    if variant == 'upstream'
      upstream_board_sum = 0
      boards_verified = 0
      value = workload.benchmark == true && boards_verified == 10 ? 1 : 0
      [value, upstream_board_sum]
    else
      matched_queens(n)
    end
  end
end

sink = 2_166_136_261

check = lambda do |value, checksum, oracle = expected, input_size = size|
  raise "oracle mismatch: expected #{oracle}, got #{value}" unless value.is_a?(Integer) && value == oracle

  sink = (((sink ^ checksum) * 16_777_619) ^ input_size) & 0xffffffff
end

timed = lambda do
  start = Process.clock_gettime(Process::CLOCK_MONOTONIC, :nanosecond)
  value, checksum = kernel.call(size)
  elapsed = Process.clock_gettime(Process::CLOCK_MONOTONIC, :nanosecond) - start
  check.call(value, checksum)
  elapsed
end

if mode == '--verify-only'
  value, checksum = kernel.call(size)
  check.call(value, checksum)
  $stdout.puts(JSON.generate({ result: value, sink: sink }))
  $stdout.flush
else
  first = timed.call
  $stdout.puts(JSON.generate({ result: expected, first_ns: first }))
  $stdout.flush

  warmup = [first]
  reached = false
  while warmup.length < max_warmup && !reached
    warmup << timed.call
    reached = stable?(warmup)
  end

  pre_val, pre_sum = kernel.call(size)
  check.call(pre_val, pre_sum)

  steady = Array.new(samples) { timed.call }

  last_val, last_sum = kernel.call(size)
  check.call(last_val, last_sum)

  probe = nil
  if mode == '--probe'
    p_val, p_sum = kernel.call(probe_size)
    previous_sink = sink
    check.call(p_val, p_sum, probe_expected, probe_size)
    probe = {
      size: probe_size,
      result: p_val,
      checksum: p_sum,
      previous_sink: previous_sink,
      sink: sink
    }
  end

  yjit_enabled = !!(defined?(RubyVM::YJIT) && RubyVM::YJIT.enabled?)
  $stdout.puts(JSON.generate({
    result_final: last_val,
    warmup_ns: warmup,
    warmup_stable: reached,
    steady_ns: steady,
    sink: sink,
    probe: probe,
    runtime: {
      engine: RUBY_ENGINE,
      version: RUBY_DESCRIPTION,
      ruby_version: RUBY_VERSION,
      yjit_enabled: yjit_enabled,
      jit_enabled: yjit_enabled
    }
  }))
  $stdout.flush
end
