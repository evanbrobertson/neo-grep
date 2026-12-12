#define _GNU_SOURCE
#include <fcntl.h>
#include <linux/openat2.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

/*
 * Cost of openat+close against openat2+close, in nanoseconds per pair.
 *
 * A security agent, tracer or sandbox that hooks `openat` makes it dearer than `openat2`,
 * which such hooks rarely cover. The harness records both numbers and warns when
 * `openat` costs more than 1.2x `openat2`, because every timing taken then differs from
 * one taken on a clean machine.
 *
 * Output format: "<openat_ns> <openat2_ns>\n" (the median of 15 rounds each).
 */
enum { ROUNDS = 15, ITERS = 100000 };

static const char *PATH = "/dev/null";

static double now_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (double)t.tv_sec * 1e9 + (double)t.tv_nsec;
}

static double round_openat(void) {
    double t0 = now_ns();
    for (int i = 0; i < ITERS; i++) {
        int fd = openat(AT_FDCWD, PATH, O_RDONLY | O_CLOEXEC);
        if (fd < 0) {
            perror("openat");
            exit(2);
        }
        close(fd);
    }
    return (now_ns() - t0) / ITERS;
}

static double round_openat2(void) {
    struct open_how how;
    memset(&how, 0, sizeof(how));
    how.flags = O_RDONLY | O_CLOEXEC;
    double t0 = now_ns();
    for (int i = 0; i < ITERS; i++) {
        int fd = (int)syscall(SYS_openat2, AT_FDCWD, PATH, &how, sizeof(how));
        if (fd < 0) {
            perror("openat2");
            exit(2);
        }
        close(fd);
    }
    return (now_ns() - t0) / ITERS;
}

static int cmp(const void *a, const void *b) {
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}

static double median(double *v, int n) {
    qsort(v, (size_t)n, sizeof(double), cmp);
    return v[n / 2];
}

int main(void) {
    double a[ROUNDS], b[ROUNDS];
    round_openat();
    round_openat2();
    /* Interleaved, so a load spike hits both calls alike. */
    for (int i = 0; i < ROUNDS; i++) {
        a[i] = round_openat();
        b[i] = round_openat2();
    }
    printf("%.0f %.0f\n", median(a, ROUNDS), median(b, ROUNDS));
    return 0;
}
