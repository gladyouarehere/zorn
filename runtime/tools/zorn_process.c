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

static void monitor(int client, int signals)
{
    struct pollfd fds[3] = {{client, POLLIN, 0}, {signals, POLLIN, 0}, {-1, POLLIN, 0}};
    int ready;
    do ready = poll(fds, 2, -1); while (ready < 0 && errno == EINTR);
    if (ready <= 0 || (fds[1].revents & POLLIN) || !(fds[0].revents & POLLIN)) return;
    char path[PATH_MAX_BYTES + 1], args[ARGV_MAX_BYTES];
    char *argv[ARGS_MAX + 2];
    if (!receive_request(client, path, args, argv)) { (void)reply(client, -EINVAL, NULL); return; }

    int pipes[4][2] = {{-1, -1}, {-1, -1}, {-1, -1}, {-1, -1}};
    for (size_t i = 0; i < 4; ++i) {
        if (pipe2(pipes[i], O_CLOEXEC) < 0) {
            int error = errno;
            close_pipes(pipes);
            (void)reply(client, -error, NULL);
            return;
        }
    }
    const int ends[] = {pipes[0][1], pipes[1][0], pipes[2][0]};
    for (size_t i = 0; i < 3; ++i) {
        if (fcntl(ends[i], F_SETFL, O_NONBLOCK) < 0) {
            int error = errno;
            close_pipes(pipes);
            (void)reply(client, -error, NULL);
            return;
        }
    }
    pid_t child = fork();
    if (child < 0) {
        int error = errno;
        close_pipes(pipes);
        (void)reply(client, -error, NULL);
        return;
    }
    if (!child) exec_child(pipes, path, argv);
    close(pipes[0][0]); pipes[0][0] = -1;
    close(pipes[1][1]); pipes[1][1] = -1;
    close(pipes[2][1]); pipes[2][1] = -1;
    close(pipes[3][1]); pipes[3][1] = -1;
    fds[2].fd = pipes[3][0];
    bool started = false;
    for (;;) {
        do ready = poll(fds, 3, -1); while (ready < 0 && errno == EINTR);
        if (ready < 0) break;
        if (fds[0].revents) break;
        if (fds[1].revents & POLLIN) {
            struct signalfd_siginfo info;
            ssize_t n = read(signals, &info, sizeof info);
            if (n != (ssize_t)sizeof info || info.ssi_signo != SIGCHLD) break;
        }
        if (!started && fds[2].revents) {
            int error = 0;
            ssize_t n;
            do n = read(pipes[3][0], &error, sizeof error); while (n < 0 && errno == EINTR);
            if (n != 0) {
                (void)reply(client, n == (ssize_t)sizeof error && error > 0 ? -error : -EIO, NULL);
                break;
            }
            if (!reply(client, 0, ends)) break;
            started = true;
            close(pipes[0][1]); pipes[0][1] = -1;
            close(pipes[1][0]); pipes[1][0] = -1;
            close(pipes[2][0]); pipes[2][0] = -1;
            close(pipes[3][0]); pipes[3][0] = -1;
            fds[2].fd = -1;
        }
        if (started) {
            int status;
            pid_t done;
            do done = waitpid(child, &status, WNOHANG); while (done < 0 && errno == EINTR);
            if (done == child) {
                child = -1;
                if (WIFEXITED(status)) (void)reply(client, 1 + WEXITSTATUS(status), NULL);
                else if (WIFSIGNALED(status)) (void)reply(client, 256 + WTERMSIG(status), NULL);
                break;
            }
            if (done < 0) break;
        }
    }
    close_pipes(pipes);
    kill_child(child);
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
    pid_t children[CLIENTS_MAX] = {0};
    struct pollfd fds[] = {{signals, POLLIN, 0}, {server, POLLIN, 0}};
    int result = EXIT_SUCCESS;
    for (;;) {
        if (poll(fds, 2, -1) < 0) {
            if (errno == EINTR) continue;
            result = EXIT_FAILURE;
            break;
        }
        if (fds[0].revents & POLLIN) {
            struct signalfd_siginfo info;
            if (read(signals, &info, sizeof info) != (ssize_t)sizeof info) { result = EXIT_FAILURE; break; }
            if (info.ssi_signo != SIGCHLD) break;
            for (size_t i = 0; i < CLIENTS_MAX; ++i)
                if (children[i] && waitpid(children[i], NULL, WNOHANG) == children[i]) children[i] = 0;
        }
        if (!(fds[1].revents & POLLIN)) continue;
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
        while (slot < CLIENTS_MAX && children[slot]) ++slot;
        if (slot == CLIENTS_MAX) (void)reply(client, -EBUSY, NULL);
        else {
            pid_t child = fork();
            if (!child) {
                close(server);
                monitor(client, signals);
                _exit(0);
            }
            if (child < 0) (void)reply(client, -errno, NULL);
            else children[slot] = child;
        }
        close(client);
    }
    close(server);
    for (size_t i = 0; i < CLIENTS_MAX; ++i) if (children[i]) (void)kill(children[i], SIGTERM);
    for (size_t i = 0; i < CLIENTS_MAX; ++i) if (children[i])
        while (waitpid(children[i], NULL, 0) < 0 && errno == EINTR) {}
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
    if (listen(server, CLIENTS_MAX) < 0) perror("listen process socket");
    else result = serve_clients(server, signals);
    struct stat current;
    if (lstat(address.sun_path, &current) == 0 && current.st_dev == original.st_dev &&
        current.st_ino == original.st_ino) (void)unlink(address.sun_path);
    close(signals);
    return result;
}
