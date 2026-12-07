// A bounded, nonblocking HTTP/1.1 server; one poll loop per worker.
#include <arpa/inet.h>
#include <atomic>
#include <cerrno>
#include <cctype>
#include <cstdlib>
#include <fcntl.h>
#include <iostream>
#include <netinet/in.h>
#include <poll.h>
#include <string>
#include <sys/socket.h>
#include <thread>
#include <unistd.h>
#include <vector>

struct Peer {
    int fd;
    std::string input, output;
    size_t sent = 0;
    bool close = false;
};

static void nonblock(int fd) {
    int flags = fcntl(fd, F_GETFL);
    if (flags < 0 || fcntl(fd, F_SETFL, flags | O_NONBLOCK) < 0) std::abort();
}

static std::string lower(std::string text) {
    for (char &c : text) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return text;
}

static void respond(Peer &p, const std::string &body, std::atomic<unsigned long long> &count) {
    auto end = p.input.find("\r\n\r\n");
    if (end == std::string::npos && p.input.size() < 8192) return;
    bool oversized = end == std::string::npos || end + 4 > 8192;
    bool valid = !oversized && p.input.compare(0, 16, "GET / HTTP/1.1\r\n") == 0 &&
                 lower(p.input).find("\r\nhost:") != std::string::npos;
    p.close = oversized || !valid || lower(p.input).find("\r\nconnection: close\r\n") != std::string::npos;
    if (oversized || !valid) {
        p.output = oversized ? "HTTP/1.1 431 Request Header Fields Too Large\r\n" : "HTTP/1.1 400 Bad Request\r\n";
        p.output += "Content-Length: 0\r\nConnection: close\r\n\r\n";
    } else {
        ++count;
        p.output = "HTTP/1.1 200 OK\r\nContent-Length: " + std::to_string(body.size()) +
            (p.close ? "\r\nConnection: close\r\n\r\n" : "\r\n\r\n") + body;
    }
}

static void worker(int listener, const std::string &body, std::atomic<unsigned long long> &count,
                   std::atomic<bool> &running) {
    std::vector<Peer> peers;
    while (running.load()) {
        std::vector<pollfd> fds{{listener, POLLIN, 0}};
        for (auto &p : peers) fds.push_back({p.fd, static_cast<short>(p.output.empty() ? POLLIN : POLLOUT), 0});
        int result = poll(fds.data(), fds.size(), 50);
        if (result < 0) { if (errno == EINTR) continue; std::abort(); }
        size_t old = peers.size();
        for (size_t j = old; j > 0; --j) {
            size_t i = j - 1;
            auto &p = peers[i];
            short events = fds[i + 1].revents;
            bool drop = events & (POLLERR | POLLNVAL);
            if (!drop && p.output.empty() && (events & (POLLIN | POLLHUP))) {
                char buffer[8192];
                ssize_t n = recv(p.fd, buffer, sizeof(buffer), 0);
                if (n > 0) { p.input.append(buffer, static_cast<size_t>(n)); respond(p, body, count); }
                else if (n == 0 || (errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR)) drop = true;
            } else if (!drop && !p.output.empty() && (events & POLLOUT)) {
                ssize_t n = send(p.fd, p.output.data() + p.sent, p.output.size() - p.sent, MSG_NOSIGNAL);
                if (n > 0) {
                    p.sent += static_cast<size_t>(n);
                    if (p.sent == p.output.size()) {
                        if (p.close) drop = true;
                        else { p.input.clear(); p.output.clear(); p.sent = 0; }
                    }
                } else if (n < 0 && errno != EAGAIN && errno != EWOULDBLOCK && errno != EINTR) drop = true;
            }
            if (drop) { ::close(p.fd); peers.erase(peers.begin() + static_cast<std::ptrdiff_t>(i)); }
        }
        if (fds[0].revents & POLLIN) {
            while (true) {
                int fd = accept(listener, nullptr, nullptr);
                if (fd < 0) { if (errno == EINTR) continue; break; }
                nonblock(fd);
                peers.push_back(Peer{fd, {}, {}, 0, false});
            }
        }
    }
    for (auto &p : peers) ::close(p.fd);
}

int main(int argc, char **argv) {
    if (argc != 3) return 2;
    int size = std::atoi(argv[1]);
    int workers = std::atoi(argv[2]);
    std::string body = size == 3 ? "ok\n" : std::string(static_cast<size_t>(size), 'x');
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0) return 1;
    int yes = 1;
    if (setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof(yes)) < 0) return 1;
    sockaddr_in address{};
    address.sin_family = AF_INET;
    address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    if (bind(fd, reinterpret_cast<sockaddr *>(&address), sizeof(address)) < 0 || listen(fd, 256) < 0) return 1;
    socklen_t len = sizeof(address);
    if (getsockname(fd, reinterpret_cast<sockaddr *>(&address), &len) < 0) return 1;
    nonblock(fd);
    std::atomic<unsigned long long> count{0};
    std::atomic<bool> running{true};
    std::vector<std::thread> threads;
    for (int i = 0; i < workers; ++i) threads.emplace_back(worker, fd, std::cref(body), std::ref(count), std::ref(running));
    std::cout << "PORT " << ntohs(address.sin_port) << std::endl;
    std::string command;
    while (std::getline(std::cin, command)) {
        if (command == "stats") std::cout << "COUNT " << count.load() << std::endl;
        if (command == "stop") break;
    }
    running = false;
    for (auto &thread : threads) thread.join();
    ::close(fd);
}
