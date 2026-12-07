// Matched-layout port of Are We Fast Yet's Bounce benchmark (see AWFY-LICENSE.md).
#include <array>
#include <cstdint>
#include <cstdlib>

namespace {

struct BounceBall {
    int32_t x, y, vx, vy;

    bool advance() {
        x += vx;
        y += vy;
        bool bounced = false;
        if (x > 500) {
            x = 500;
            vx = -std::abs(vx);
            bounced = true;
        }
        if (x < 0) {
            x = 0;
            vx = std::abs(vx);
            bounced = true;
        }
        if (y > 500) {
            y = 500;
            vy = -std::abs(vy);
            bounced = true;
        }
        if (y < 0) {
            y = 0;
            vy = std::abs(vy);
            bounced = true;
        }
        return bounced;
    }
};

int32_t next_random(int32_t &seed) {
    seed = (seed * 1309 + 13849) & 65535;
    return seed;
}

uint64_t matched_bounce() {
    int32_t seed = 74755;
    std::array<BounceBall, 100> balls{};
    for (auto &ball : balls) {
        ball = {next_random(seed) % 500, next_random(seed) % 500,
                next_random(seed) % 300 - 150, next_random(seed) % 300 - 150};
    }
    int32_t bounces = 0;
    for (int tick = 0; tick < 50; ++tick) {
        for (auto &ball : balls) {
            if (ball.advance()) {
                ++bounces;
            }
        }
    }
    return static_cast<uint64_t>(bounces);
}

} // namespace
