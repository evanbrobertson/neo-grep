#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

/*
 * Minimal piped-stdout timer and kernel peak-RSS (wait4 ru_maxrss) harness.
 * Avoids /dev/null short-circuiting and avoids high-RSS wrapper processes
 * (such as Python) inflating child ru_maxrss across fork() on Linux.
 *
 * Output format: "<wall_ms> <maxrss_kib> <exit_code> <stdout_bytes>\n"
 */
int main(int argc, char **argv) {
    if (argc < 4) {
        fprintf(stderr, "usage: measure <pipe|null> <cwd> <cmd> [args...]\n");
        return 2;
    }
    int use_pipe = strcmp(argv[1], "pipe") == 0;
    const char *cwd = argv[2];
    char **cmd = &argv[3];

    int pfd[2] = {-1, -1};
    if (use_pipe && pipe(pfd) != 0) {
        perror("pipe");
        return 2;
    }
#ifdef F_SETPIPE_SZ
    if (use_pipe) {
        (void)fcntl(pfd[1], F_SETPIPE_SZ, 1048576);
    }
#endif

    struct timespec t0, t1;
    clock_gettime(CLOCK_MONOTONIC, &t0);

    pid_t pid = fork();
    if (pid < 0) {
        perror("fork");
        return 2;
    }
    if (pid == 0) {
        if (chdir(cwd) != 0) {
            _exit(126);
        }
        int dn = open("/dev/null", O_RDWR);
        if (dn >= 0) {
            dup2(dn, 0);
            dup2(dn, 2);
            if (!use_pipe) {
                dup2(dn, 1);
            }
            if (dn > 2) {
                close(dn);
            }
        }
        if (use_pipe) {
            dup2(pfd[1], 1);
            close(pfd[0]);
            close(pfd[1]);
        }
        execvp(cmd[0], cmd);
        _exit(127);
    }

    size_t total_bytes = 0;
    if (use_pipe) {
        close(pfd[1]);
        static char buf[262144];
        for (;;) {
            ssize_t n = read(pfd[0], buf, sizeof(buf));
            if (n > 0) {
                total_bytes += (size_t)n;
            } else if (n == 0) {
                break;
            } else if (errno != EINTR) {
                break;
            }
        }
        close(pfd[0]);
    }

    int status = 0;
    struct rusage ru;
    if (wait4(pid, &status, 0, &ru) < 0) {
        perror("wait4");
        return 2;
    }
    clock_gettime(CLOCK_MONOTONIC, &t1);
    double ms = (double)(t1.tv_sec - t0.tv_sec) * 1000.0 +
                (double)(t1.tv_nsec - t0.tv_nsec) / 1e6;
    int code = WIFEXITED(status) ? WEXITSTATUS(status) : -1;
    printf("%.3f %ld %d %zu\n", ms, ru.ru_maxrss, code, total_bytes);
    return 0;
}
