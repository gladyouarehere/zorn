// Drives the unmodified upstream AWFY C++ Havlak benchmark (havlak.h,
// Copyright 2011 Google Inc., Apache-2.0; see AWFY-LICENSE.md).
//
// Usage: havlak-cpp INNER WARMUP SAMPLES. Every global operator new/delete is
// replaced by a counting wrapper around malloc/free, so each timed sample
// reports the allocator calls and requested bytes of its own invocation.
#include <array>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <iostream>
#include <new>
#include <stdexcept>
#include <string>
#include <vector>

// havlak.h is not self-contained: upstream run.h supplies Benchmark and
// IdentityDictionary through headers included before it.
#include "benchmark.h"
#include "som/identity_dictionary.h"
#include "havlak.h"

namespace {
// The program is single-threaded, so plain counters suffice.
std::uint64_t newCalls = 0;
std::uint64_t deleteCalls = 0;
std::uint64_t requestedBytes = 0;

void* countedMalloc(std::size_t size) noexcept {
  void* p = std::malloc(size == 0 ? 1 : size);
  if (p != nullptr) {
    newCalls += 1;
    requestedBytes += size;
  }
  return p;
}

void* countedAligned(std::size_t size, std::align_val_t align) noexcept {
  std::size_t alignment = static_cast<std::size_t>(align);
  if (alignment < sizeof(void*)) alignment = sizeof(void*);
  void* p = nullptr;
  if (posix_memalign(&p, alignment, size == 0 ? 1 : size) != 0) return nullptr;
  newCalls += 1;
  requestedBytes += size;
  return p;
}

void countedFree(void* p) noexcept {
  if (p == nullptr) return;
  deleteCalls += 1;
  std::free(p);
}

void* throwIfNull(void* p) {
  if (p == nullptr) throw std::bad_alloc();
  return p;
}
}  // namespace

void* operator new(std::size_t size) { return throwIfNull(countedMalloc(size)); }
void* operator new[](std::size_t size) { return throwIfNull(countedMalloc(size)); }
void* operator new(std::size_t size, const std::nothrow_t&) noexcept { return countedMalloc(size); }
void* operator new[](std::size_t size, const std::nothrow_t&) noexcept { return countedMalloc(size); }
void* operator new(std::size_t size, std::align_val_t align) {
  return throwIfNull(countedAligned(size, align));
}
void* operator new[](std::size_t size, std::align_val_t align) {
  return throwIfNull(countedAligned(size, align));
}
void* operator new(std::size_t size, std::align_val_t align, const std::nothrow_t&) noexcept {
  return countedAligned(size, align);
}
void* operator new[](std::size_t size, std::align_val_t align, const std::nothrow_t&) noexcept {
  return countedAligned(size, align);
}

void operator delete(void* p) noexcept { countedFree(p); }
void operator delete[](void* p) noexcept { countedFree(p); }
void operator delete(void* p, std::size_t) noexcept { countedFree(p); }
void operator delete[](void* p, std::size_t) noexcept { countedFree(p); }
void operator delete(void* p, std::align_val_t) noexcept { countedFree(p); }
void operator delete[](void* p, std::align_val_t) noexcept { countedFree(p); }
void operator delete(void* p, std::size_t, std::align_val_t) noexcept { countedFree(p); }
void operator delete[](void* p, std::size_t, std::align_val_t) noexcept { countedFree(p); }
void operator delete(void* p, const std::nothrow_t&) noexcept { countedFree(p); }
void operator delete[](void* p, const std::nothrow_t&) noexcept { countedFree(p); }
void operator delete(void* p, std::align_val_t, const std::nothrow_t&) noexcept { countedFree(p); }
void operator delete[](void* p, std::align_val_t, const std::nothrow_t&) noexcept { countedFree(p); }

namespace {
struct Counters {
  std::uint64_t newCalls, deleteCalls, requestedBytes;
};

Counters readCounters() { return {newCalls, deleteCalls, requestedBytes}; }

// Decimal digits only, at most INT32_MAX.
int parseCount(const char* text) {
  if (*text == '\0') throw std::invalid_argument("empty argument");
  std::int64_t value = 0;
  for (const char* c = text; *c != '\0'; ++c) {
    if (*c < '0' || *c > '9') throw std::invalid_argument(std::string("not a decimal integer: ") + text);
    value = value * 10 + (*c - '0');
    if (value > INT32_MAX) throw std::invalid_argument(std::string("argument too large: ") + text);
  }
  return static_cast<int>(value);
}

// Upstream Havlak.verifyResult, kept here because the upstream version writes
// to stdout for an unknown INNER value.
std::int32_t expectedLoops(int inner) {
  switch (inner) {
    case 15000: return 46602;
    case 1500: return 6102;
    case 150: return 2052;
    case 15: return 1647;
    case 1: return 1605;
    default: throw std::invalid_argument("no oracle result for INNER " + std::to_string(inner));
  }
}
constexpr std::int32_t kExpectedNodes = 5213;

std::int64_t packChecked(const std::array<int32_t, 2>& r, int inner) {
  if (r[0] != expectedLoops(inner) || r[1] != kExpectedNodes) {
    throw std::runtime_error("Havlak oracle mismatch: loops " + std::to_string(r[0]) + ", nodes " +
                             std::to_string(r[1]));
  }
  return static_cast<std::int64_t>(r[0]) * 4294967296LL + r[1];
}

struct Sample {
  long long ns;
  Counters before, after;
};
}  // namespace

int main(int argc, char** argv) {
  try {
    if (argc != 4) throw std::invalid_argument("usage: havlak-cpp INNER WARMUP SAMPLES");
    const int inner = parseCount(argv[1]);
    const int warmup = parseCount(argv[2]);
    const int samples = parseCount(argv[3]);
    if (samples < 1) throw std::invalid_argument("SAMPLES must be at least 1");
    expectedLoops(inner);

    std::vector<Sample> timed;
    timed.reserve(static_cast<std::size_t>(samples));
    std::int64_t first = 0, last = 0;
    for (int i = 0; i < warmup + samples; ++i) {
      std::array<int32_t, 2> r{};
      Sample s{};
      s.before = readCounters();
      const auto start = std::chrono::steady_clock::now();
      // As in upstream Havlak::inner_benchmark_loop, the temporary app is
      // destroyed at the end of this full-expression: inside the timer and
      // inside the counter window.
      r = LoopTesterApp().main(inner, 50, 10, 10, 5);
      const auto stop = std::chrono::steady_clock::now();
      s.after = readCounters();
      s.ns = std::chrono::duration_cast<std::chrono::nanoseconds>(stop - start).count();
      last = packChecked(r, inner);
      if (i == 0) first = last;
      if (i >= warmup) timed.push_back(s);
    }

    std::string out = "{\"result\": " + std::to_string(first) + ", \"result_final\": " + std::to_string(last) +
                      ", \"ns_per_step\": [";
    for (std::size_t i = 0; i < timed.size(); ++i) out += (i ? ", " : "") + std::to_string(timed[i].ns);
    out += "], \"allocations\": [";
    for (std::size_t i = 0; i < timed.size(); ++i) {
      const Sample& s = timed[i];
      out += (i ? ", " : "");
      out += "{\"new_calls\": " + std::to_string(s.after.newCalls - s.before.newCalls) +
             ", \"delete_calls\": " + std::to_string(s.after.deleteCalls - s.before.deleteCalls) +
             ", \"requested_bytes\": " + std::to_string(s.after.requestedBytes - s.before.requestedBytes) + "}";
    }
    out += "]}\n";
    std::fputs(out.c_str(), stdout);
    return std::fflush(stdout) == 0 ? 0 : 1;
  } catch (const std::exception& e) {
    std::cerr << "havlak-cpp: " << e.what() << '\n';
    return 1;
  }
}
