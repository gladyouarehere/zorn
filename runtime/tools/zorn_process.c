#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <signal.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/signalfd.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

#define CLIENTS_MAX 16
#define CONNECTIONS_MAX (CLIENTS_MAX + 1)
#define PATH_MAX_BYTES 4096
#define ARGV_MAX_BYTES 8192
#define ARGS_MAX 64

static bool reply(int fd, int32_t value, const int *fds)
{
    struct iovec iov = {&value, sizeof value};
    union { struct cmsghdr align; char bytes[CMSG_SPACE(3 * sizeof(int))]; } control = {0};
    struct msghdr msg = {0};
    msg.msg_iov = &iov;
    msg.msg_iovlen = 1;
    if (fds) {
        msg.msg_control = control.bytes;
        msg.msg_controllen = sizeof control.bytes;
        struct cmsghdr *cmsg = CMSG_FIRSTHDR(&msg);
        cmsg->cmsg_level = SOL_SOCKET;
        cmsg->cmsg_type = SCM_RIGHTS;
        cmsg->cmsg_len = CMSG_LEN(3 * sizeof(int));
        memcpy(CMSG_DATA(cmsg), fds, 3 * sizeof(int));
    }
    ssize_t n;
    do n = sendmsg(fd, &msg, MSG_NOSIGNAL); while (n < 0 && errno == EINTR);
    return n == (ssize_t)sizeof value;
}

static void close_pipes(int pipes[4][2])
{
    for (size_t i = 0; i < 4; ++i)
        for (size_t j = 0; j < 2; ++j)
            if (pipes[i][j] >= 0) { close(pipes[i][j]); pipes[i][j] = -1; }
}

static void child_error(int fd, int error)
{
    const char *p = (const char *)&error;
    size_t left = sizeof error;
    while (left) {
        ssize_t n = write(fd, p, left);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) break;
        p += n;
        left -= (size_t)n;
    }
    _exit(127);
}

static void exec_child(int pipes[4][2], char *path, char **argv)
{
    int error_fd = pipes[3][1];
    if (dup2(pipes[0][0], STDIN_FILENO) < 0 ||
        dup2(pipes[1][1], STDOUT_FILENO) < 0 ||
        dup2(pipes[2][1], STDERR_FILENO) < 0) child_error(error_fd, errno);

    /* Keep the error pipe until exec; no other inherited descriptor may escape. */
    bool closed = false;
#ifdef SYS_close_range
    if (syscall(SYS_close_range, 3u, (unsigned int)error_fd - 1u, 0u) == 0 &&
        syscall(SYS_close_range, (unsigned int)error_fd + 1u, UINT_MAX, 0u) == 0)
        closed = true;
#endif
    if (!closed) {
        struct rlimit limit;
        if (getrlimit(RLIMIT_NOFILE, &limit) < 0) child_error(error_fd, errno);
        rlim_t max = limit.rlim_max;
        if (max == RLIM_INFINITY || max > INT_MAX) max = INT_MAX;
        for (int fd = 3; (rlim_t)fd < max; ++fd) if (fd != error_fd) close(fd);
    }
    struct sigaction action = {0};
    action.sa_handler = SIG_DFL;
    sigemptyset(&action.sa_mask);
    for (int sig = 1; sig < NSIG; ++sig) {
        if (sig == SIGKILL || sig == SIGSTOP) continue;
        if (sigaction(sig, &action, NULL) < 0 && errno != EINVAL) child_error(error_fd, errno);
    }
    sigset_t empty;
    sigemptyset(&empty);
    if (sigprocmask(SIG_SETMASK, &empty, NULL) < 0) child_error(error_fd, errno);
    char *env[] = {NULL};
    execve(path, argv, env);
    child_error(error_fd, errno);
}

static void kill_child(pid_t child)
{
    if (child <= 0) return;
    (void)kill(child, SIGKILL);
    while (waitpid(child, NULL, 0) < 0 && errno == EINTR) {}
}

static bool receive_request(int client, char *path, char *args, char **argv)
{
    unsigned char packet[2 * sizeof(uint32_t) + PATH_MAX_BYTES + ARGV_MAX_BYTES];
    ssize_t n;
    do n = recv(client, packet, sizeof packet, MSG_TRUNC); while (n < 0 && errno == EINTR);
    if (n < (ssize_t)(2 * sizeof(uint32_t)) || (size_t)n > sizeof packet) return false;
    uint32_t path_len, args_len;
    memcpy(&path_len, packet, sizeof path_len);
    memcpy(&args_len, packet + sizeof path_len, sizeof args_len);
    if (!path_len || path_len > PATH_MAX_BYTES || args_len > ARGV_MAX_BYTES ||
        (size_t)n != 2 * sizeof(uint32_t) + (size_t)path_len + (size_t)args_len) return false;
    const unsigned char *src = packet + 2 * sizeof(uint32_t);
    if (src[0] != '/' || memchr(src, 0, path_len)) return false;
    memcpy(path, src, path_len);
    path[path_len] = '\0';
    memcpy(args, src + path_len, args_len);
    if (args_len && args[args_len - 1] != '\0') return false;
    argv[0] = path;
    size_t count = 0;
    for (size_t i = 0; i < args_len;) {
        if (count == ARGS_MAX) return false;
        argv[++count] = args + i;
        i += strlen(args + i) + 1;
    }
    argv[count + 1] = NULL;
    return true;
}

typedef struct {
    int client, error_fd, ends[3];
    pid_t pid;
    int status, error;
    bool launched, started, exited;
} process_client_t;

static void reset_client(process_client_t *c)
{
    *c = (process_client_t){.client = -1, .error_fd = -1, .ends = {-1, -1, -1}};
}

static void disconnect_client(process_client_t *c)
{
    if (c->client >= 0) close(c->client);
    if (c->error_fd >= 0) close(c->error_fd);
    for (size_t i = 0; i < 3; ++i) if (c->ends[i] >= 0) close(c->ends[i]);
    c->client = c->error_fd = -1;
    for (size_t i = 0; i < 3; ++i) c->ends[i] = -1;
    if (c->pid > 0) (void)kill(c->pid, SIGKILL);
    else reset_client(c);
}

static void finish_client(process_client_t *c)
{
    if (!c->exited || (!c->started && !c->error)) return;
    (void)reply(c->client, c->error ? c->error : c->status, NULL);
    disconnect_client(c);
}

static void reap_children(process_client_t clients[CONNECTIONS_MAX])
{
    for (;;) {
        int status;
        pid_t child = waitpid(-1, &status, WNOHANG);
        if (child < 0 && errno == EINTR) continue;
        if (child <= 0) return;
        for (size_t i = 0; i < CONNECTIONS_MAX; ++i) {
            process_client_t *c = &clients[i];
            if (c->pid != child) continue;
            c->pid = 0;
            c->exited = true;
            c->status = WIFEXITED(status) ? 1 + WEXITSTATUS(status) :
                        WIFSIGNALED(status) ? 256 + WTERMSIG(status) : -EIO;
            if (c->client < 0) reset_client(c);
            else finish_client(c);
            break;
        }
    }
}

static int start_child(process_client_t *c, char *path, char **argv)
{
    int pipes[4][2] = {{-1, -1}, {-1, -1}, {-1, -1}, {-1, -1}};
    for (size_t i = 0; i < 4; ++i) {
        if (pipe2(pipes[i], O_CLOEXEC) < 0) {
            int error = errno;
            close_pipes(pipes);
            return -error;
        }
    }
    const int ends[] = {pipes[0][1], pipes[1][0], pipes[2][0]};
    for (size_t i = 0; i < 3; ++i) {
        if (fcntl(ends[i], F_SETFL, O_NONBLOCK) < 0) {
            int error = errno;
            close_pipes(pipes);
            return -error;
        }
    }
    pid_t child = fork();
    if (child < 0) {
        int error = errno;
        close_pipes(pipes);
        return -error;
    }
    if (!child) exec_child(pipes, path, argv);
    close(pipes[0][0]);
    close(pipes[1][1]);
    close(pipes[2][1]);
    close(pipes[3][1]);
    c->pid = child;
    c->launched = true;
    memcpy(c->ends, ends, sizeof c->ends);
    c->error_fd = pipes[3][0];
    return 0;
}

static void child_started(process_client_t *c)
{
    int error = 0;
    ssize_t n;
    do n = read(c->error_fd, &error, sizeof error); while (n < 0 && errno == EINTR);
    close(c->error_fd);
    c->error_fd = -1;
    if (n == 0) {
        if (!reply(c->client, 0, c->ends)) { disconnect_client(c); return; }
        c->started = true;
    } else {
        c->error = n == (ssize_t)sizeof error && error > 0 ? -error : -EIO;
        if (c->pid > 0) (void)kill(c->pid, SIGKILL);
    }
    for (size_t i = 0; i < 3; ++i) { close(c->ends[i]); c->ends[i] = -1; }
    finish_client(c);
}

static bool socket_address(struct sockaddr_un *address, socklen_t *length)
{
    const char *path = getenv("ZORN_PROCESS_SOCKET");
    if (!path || path[0] != '/') return false;
    size_t n = strlen(path);
    if (n >= sizeof address->sun_path) return false;
    memcpy(address->sun_path, path, n + 1);
    char parent[sizeof address->sun_path];
    memcpy(parent, path, n + 1);
    char *slash = strrchr(parent, '/');
    if (slash == parent) slash[1] = '\0';
    else *slash = '\0';
    struct stat st;
    if (lstat(parent, &st) < 0 || !S_ISDIR(st.st_mode) || st.st_uid != geteuid() || (st.st_mode & 0777) != 0700)
        return false;
    address->sun_family = AF_UNIX;
    *length = (socklen_t)(offsetof(struct sockaddr_un, sun_path) + n + 1);
    return true;
}

static int serve_clients(int server, int signals)
{
    process_client_t clients[CONNECTIONS_MAX];
    for (size_t i = 0; i < CONNECTIONS_MAX; ++i) reset_client(&clients[i]);
    int result = EXIT_SUCCESS;
    for (;;) {
        size_t active = 0;
        bool stopping = false, room = false;
        for (size_t i = 0; i < CONNECTIONS_MAX; ++i) {
            process_client_t *c = &clients[i];
            if (c->pid > 0) {
                ++active;
                if (c->client < 0 || c->error) stopping = true;
            } else if (c->client < 0) room = true;
        }
        struct pollfd fds[2 + 2 * CONNECTIONS_MAX] = {{signals, POLLIN, 0}, {room ? server : -1, POLLIN, 0}};
        for (size_t i = 0; i < CONNECTIONS_MAX; ++i) {
            process_client_t *c = &clients[i];
            short events = !c->launched && active == CLIENTS_MAX && stopping ? 0 : POLLIN;
            fds[2 + i] = (struct pollfd){c->client, events, 0};
            fds[2 + CONNECTIONS_MAX + i] = (struct pollfd){c->error_fd, POLLIN, 0};
        }
        if (poll(fds, 2 + 2 * CONNECTIONS_MAX, -1) < 0) {
            if (errno == EINTR) continue;
            result = EXIT_FAILURE;
            break;
        }
        if (fds[0].revents & POLLIN) {
            struct signalfd_siginfo info;
            ssize_t n;
            do n = read(signals, &info, sizeof info); while (n < 0 && errno == EINTR);
            if (n != (ssize_t)sizeof info) { result = EXIT_FAILURE; break; }
            if (info.ssi_signo != SIGCHLD) break;
        }
        reap_children(clients);
        for (size_t i = 0; i < CONNECTIONS_MAX; ++i) {
            process_client_t *c = &clients[i];
            short events = fds[2 + i].revents;
            if (c->client != fds[2 + i].fd || c->client < 0) continue;
            if ((events & (POLLERR | POLLHUP | POLLNVAL | POLLRDHUP)) ||
                (c->launched && (events & POLLIN))) disconnect_client(c);
        }
        for (size_t i = 0; i < CONNECTIONS_MAX; ++i) {
            process_client_t *c = &clients[i];
            struct pollfd *p = &fds[2 + CONNECTIONS_MAX + i];
            if (c->error_fd >= 0 && c->error_fd == p->fd && p->revents) child_started(c);
        }
        reap_children(clients);
        for (size_t i = 0; i < CONNECTIONS_MAX; ++i) {
            process_client_t *c = &clients[i];
            if (c->client < 0 || c->client != fds[2 + i].fd || c->launched ||
                !(fds[2 + i].revents & POLLIN)) continue;
            active = 0;
            stopping = false;
            for (size_t j = 0; j < CONNECTIONS_MAX; ++j) {
                if (clients[j].pid > 0) {
                    ++active;
                    if (clients[j].client < 0 || clients[j].error) stopping = true;
                }
            }
            if (active == CLIENTS_MAX && stopping) continue;
            char path[PATH_MAX_BYTES + 1], args[ARGV_MAX_BYTES];
            char *argv[ARGS_MAX + 2];
            int error = !receive_request(c->client, path, args, argv) ? -EINVAL :
                        active == CLIENTS_MAX ? -EBUSY : start_child(c, path, argv);
            if (error) { (void)reply(c->client, error, NULL); disconnect_client(c); }
        }
        if (fds[1].revents & POLLIN) {
            int client = accept4(server, NULL, NULL, SOCK_NONBLOCK | SOCK_CLOEXEC);
            if (client < 0) {
                if (errno == EINTR || errno == EAGAIN) continue;
                result = EXIT_FAILURE;
                break;
            }
            struct ucred peer;
            socklen_t length = sizeof peer;
            if (getsockopt(client, SOL_SOCKET, SO_PEERCRED, &peer, &length) < 0 ||
                length != sizeof peer || peer.uid != geteuid()) { close(client); continue; }
            size_t slot = 0;
            while (slot < CONNECTIONS_MAX && (clients[slot].client >= 0 || clients[slot].pid > 0)) ++slot;
            if (slot < CONNECTIONS_MAX) clients[slot].client = client;
            else close(client);
        }
    }
    close(server);
    for (size_t i = 0; i < CONNECTIONS_MAX; ++i) disconnect_client(&clients[i]);
    for (size_t i = 0; i < CONNECTIONS_MAX; ++i) kill_child(clients[i].pid);
    return result;
}

int main(void)
{
    /* Make pipe descriptors distinct from the child's standard descriptors. */
    for (int fd = 0; fd < 3; ++fd) {
        if (fcntl(fd, F_GETFD) < 0 && errno == EBADF) {
            int replacement = open("/dev/null", O_RDWR);
            if (replacement < 0) return EXIT_FAILURE;
            if (replacement != fd) {
                if (dup2(replacement, fd) < 0) return EXIT_FAILURE;
                close(replacement);
            }
        }
    }
    struct sockaddr_un address = {0};
    socklen_t length;
    if (!socket_address(&address, &length)) {
        fprintf(stderr, "process socket needs an absolute path in a private, owned directory\n");
        return EXIT_FAILURE;
    }
    sigset_t mask;
    sigemptyset(&mask);
    sigaddset(&mask, SIGINT);
    sigaddset(&mask, SIGTERM);
    sigaddset(&mask, SIGCHLD);
    if (sigprocmask(SIG_BLOCK, &mask, NULL) < 0 || signal(SIGCHLD, SIG_DFL) == SIG_ERR ||
        signal(SIGINT, SIG_DFL) == SIG_ERR || signal(SIGTERM, SIG_DFL) == SIG_ERR) {
        perror("set process signals");
        return EXIT_FAILURE;
    }
    int signals = signalfd(-1, &mask, SFD_CLOEXEC);
    if (signals < 0) { perror("signalfd"); return EXIT_FAILURE; }
    int server = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    if (server < 0) { perror("socket"); return EXIT_FAILURE; }
    mode_t old_mask = umask(0177);
    int bound = bind(server, (struct sockaddr *)&address, length);
    umask(old_mask);
    if (bound < 0) { perror("bind process socket"); return EXIT_FAILURE; }
    struct stat original;
    if (lstat(address.sun_path, &original) < 0) { perror("stat process socket"); return EXIT_FAILURE; }
    int result = EXIT_FAILURE;
    if (listen(server, SOMAXCONN) < 0) perror("listen process socket");
    else result = serve_clients(server, signals);
    struct stat current;
    if (lstat(address.sun_path, &current) == 0 && current.st_dev == original.st_dev &&
        current.st_ino == original.st_ino) (void)unlink(address.sun_path);
    close(signals);
    return result;
}
