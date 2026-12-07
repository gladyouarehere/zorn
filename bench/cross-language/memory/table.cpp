#include <array>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <vector>

using Block = std::array<std::uint8_t, 4096>;
using Table = std::vector<std::unique_ptr<Block>>;

extern "C" void *table_create(std::size_t count) {
    auto table = std::make_unique<Table>();
    table->reserve(count);
    for (std::size_t i = 0; i < count; ++i) {
        auto block = std::make_unique<Block>();
        (*block)[0] = 1;
        (*block)[4095] = 2;
        table->push_back(std::move(block));
    }
    return table.release();
}
extern "C" std::uint64_t table_checksum(const void *ptr) {
    const auto &table = *static_cast<const Table *>(ptr);
    std::uint64_t sum = 0;
    for (const auto &block : table) sum += (*block)[0] + (*block)[4095];
    return sum;
}
extern "C" void table_destroy(void *ptr) { delete static_cast<Table *>(ptr); }
