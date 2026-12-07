// Adapter for the unmodified AWFY C++ Json parser (see AWFY-LICENSE.md).
#include <chrono>
#include <fstream>
#include <iostream>
#include <iterator>
#include <stdexcept>
#include <string>
#include <vector>
#include "json.h"

static unsigned kernel(Json& bench) {
    std::any result = bench.benchmark();
    const auto* root = std::any_cast<const JsonValue*>(result);
    bool ok = root->isObject();
    if (ok) {
        const auto* head = root->asObject()->get("head");
        const auto* ops = root->asObject()->get("operations");
        ok = head->isObject() && head->asObject()->get("requestCounter")->toString() == "4" &&
             ops->isArray() && ops->asArray()->size() == 156;
        if (ok) {
            const auto* first = ops->asArray()->get(0);
            ok = first->isArray() && first->asArray()->size() == 2 &&
                 first->asArray()->get(0)->isString() && first->asArray()->get(1)->isString();
        }
    }
    // verify_result also deletes the complete tree, as in the AWFY harness.
    if (!bench.verify_result(result) || !ok) throw std::runtime_error("Json oracle mismatch");
    return 156;
}

int main(int argc, char** argv) {
    try {
        if (argc != 4) throw std::runtime_error("fixture warmup samples");
        std::ifstream file(argv[1], std::ios::binary);
        if (!file) throw std::runtime_error("cannot read fixture");
        std::string input{std::istreambuf_iterator<char>(file), std::istreambuf_iterator<char>()};
        if (input != rapBenchmarkMinified) throw std::runtime_error("upstream fixture mismatch");
        const int warmup = std::stoi(argv[2]), samples = std::stoi(argv[3]);
        if (warmup < 0 || samples < 1) throw std::runtime_error("invalid iteration count");
        Json bench;
        const unsigned first = kernel(bench);
        for (int i = 0; i < warmup; ++i) kernel(bench);
        std::vector<long long> times;
        unsigned last = 0;
        for (int i = 0; i < samples; ++i) {
            auto start = std::chrono::steady_clock::now();
            last = kernel(bench);
            times.push_back(std::chrono::duration_cast<std::chrono::nanoseconds>(
                std::chrono::steady_clock::now() - start).count());
        }
        std::cout << "{\"result\":" << first << ",\"result_final\":" << last << ",\"ns_per_step\":[";
        for (size_t i = 0; i < times.size(); ++i) std::cout << (i ? "," : "") << times[i];
        std::cout << "]}\n";
        return 0;
    } catch (const std::exception& e) { std::cerr << e.what() << '\n'; return 1; }
}
