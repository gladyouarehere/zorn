#include <chrono>
#include <cstdlib>
#include <fstream>
#include <iostream>
#include <iterator>
#include <new>
#include <stdexcept>
#include <string>
#include <vector>

static bool counting;
static size_t allocations;
void *operator new(std::size_t n) {
    if (counting) ++allocations;
    if (void *p = std::malloc(n ? n : 1)) return p;
    throw std::bad_alloc();
}
void *operator new[](std::size_t n) { return ::operator new(n); }
void operator delete(void *p) noexcept { std::free(p); }
void operator delete[](void *p) noexcept { std::free(p); }
void operator delete(void *p, std::size_t) noexcept { std::free(p); }
void operator delete[](void *p, std::size_t) noexcept { std::free(p); }

struct Node { bool array; std::string text; std::vector<Node> children; };

struct Parser {
    const std::string &s;
    int fmt;
    size_t pos = 0;
    bool starts(const char *token) const { return s.compare(pos, std::char_traits<char>::length(token), token) == 0; }
    void eat(const char *token) {
        if (!starts(token)) throw std::runtime_error("unexpected token");
        pos += std::char_traits<char>::length(token);
    }
    void ws() { while (pos < s.size() && (s[pos] == ' ' || s[pos] == '\t' || s[pos] == '\r' || s[pos] == '\n')) ++pos; }
    Node text() {
        const bool xml = fmt == 2;
        eat(xml ? "<string>" : "\"");
        Node n{false, {}, {}};
        for (;;) {
            if (pos == s.size()) throw std::runtime_error("unterminated string");
            unsigned char c = static_cast<unsigned char>(s[pos++]);
            if (xml && c == '<') { --pos; eat("</string>"); break; }
            if (!xml && c == '"') break;
            if (xml && c == '&') {
                if (starts("amp;")) { eat("amp;"); c = '&'; }
                else if (starts("lt;")) { eat("lt;"); c = '<'; }
                else if (starts("gt;")) { eat("gt;"); c = '>'; }
                else if (starts("quot;")) { eat("quot;"); c = '"'; }
                else if (starts("apos;")) { eat("apos;"); c = '\''; }
                else throw std::runtime_error("entity");
            } else if (!xml && c == '\\') {
                if (pos == s.size()) throw std::runtime_error("escape");
                c = static_cast<unsigned char>(s[pos++]);
                if (c == 'n') c = '\n'; else if (c == 't') c = '\t'; else if (c == 'r') c = '\r';
                else if (c != '"' && c != '\\') throw std::runtime_error("escape");
            } else if (!(c >= 32 && c < 127) && !(xml && (c == '\t' || c == '\r' || c == '\n'))) {
                throw std::runtime_error("character");
            }
            n.text.push_back(static_cast<char>(c));
        }
        return n;
    }
    Node value() {
        ws();
        if (pos == s.size()) throw std::runtime_error("missing value");
        const bool xml = fmt == 2, sexp = fmt == 3;
        const char *open = xml ? "<array>" : sexp ? "(" : "[";
        const char *close = xml ? "</array>" : sexp ? ")" : "]";
        if (!starts(open)) return text();
        eat(open);
        Node n{true, {}, {}};
        for (;;) {
            const size_t before = pos;
            ws();
            if (starts(close)) { eat(close); return n; }
            if (!n.children.empty() && sexp && before == pos) throw std::runtime_error("missing separator");
            if (!n.children.empty() && !xml && !sexp) eat(",");
            n.children.push_back(value());
        }
    }
    Node parse() {
        ws();
        if (fmt == 0) { eat("value"); ws(); eat("="); }
        Node root = value();
        ws();
        if (pos != s.size()) throw std::runtime_error("trailing input");
        return root;
    }
};

static void write_value(const Node &n, int fmt, std::string &out) {
    if (!n.array) {
        out += fmt == 2 ? "<string>" : "\"";
        for (char c : n.text) {
            if (fmt == 2 && c == '&') out += "&amp;";
            else if (fmt == 2 && c == '<') out += "&lt;";
            else if (fmt == 2 && c == '>') out += "&gt;";
            else if (fmt != 2 && c == '"') out += "\\\"";
            else if (fmt != 2 && c == '\\') out += "\\\\";
            else if (fmt != 2 && c == '\n') out += "\\n";
            else if (fmt != 2 && c == '\t') out += "\\t";
            else if (fmt != 2 && c == '\r') out += "\\r";
            else out += c;
        }
        out += fmt == 2 ? "</string>" : "\"";
    } else {
        out += fmt == 2 ? "<array>" : fmt == 3 ? "(" : "[";
        for (size_t i = 0; i < n.children.size(); ++i) {
            if (i) out += fmt == 2 ? "" : fmt == 3 ? " " : ",";
            write_value(n.children[i], fmt, out);
        }
        out += fmt == 2 ? "</array>" : fmt == 3 ? ")" : "]";
    }
}
static std::string serialize(const Node &n, int fmt) {
    std::string out;
    if (fmt == 0) out += "value=";
    write_value(n, fmt, out);
    out += '\n';
    return out;
}
static void save(const char *path, const std::string &data) {
    std::ofstream out(path, std::ios::binary);
    out.write(data.data(), static_cast<std::streamsize>(data.size()));
    if (!out) throw std::runtime_error("write");
}
int main(int argc, char **argv) {
    try {
        if (argc != 5) throw std::runtime_error("usage");
        std::ifstream in(argv[1], std::ios::binary);
        if (!in) throw std::runtime_error("read");
        std::string data{std::istreambuf_iterator<char>(in), std::istreambuf_iterator<char>()};
        int fmt = std::stoi(argv[2]);
        if (fmt < 0 || fmt > 3) throw std::runtime_error("format");
        using clock = std::chrono::steady_clock;
        allocations = 0; counting = true; auto start = clock::now();
        Node root = Parser{data, fmt}.parse();
        auto parse_ns = std::chrono::duration_cast<std::chrono::nanoseconds>(clock::now() - start).count();
        counting = false; auto parse_allocations = allocations;
        allocations = 0; counting = true; start = clock::now();
        auto result = serialize(root, fmt);
        auto serialize_ns = std::chrono::duration_cast<std::chrono::nanoseconds>(clock::now() - start).count();
        counting = false; auto serialize_allocations = allocations;
        save(argv[3], result);
        save(argv[4], serialize(root, 3));
        std::cout << "{\"parse_ns\":" << parse_ns << ",\"serialize_ns\":" << serialize_ns
                  << ",\"parse_allocations\":" << parse_allocations
                  << ",\"serialize_allocations\":" << serialize_allocations << "}\n";
    } catch (const std::exception &e) { std::cerr << e.what() << '\n'; return 2; }
}
