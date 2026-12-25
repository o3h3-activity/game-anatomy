/* Stock rcheevos file/CD readers: no project code or fixture callbacks. */
#include "rc_hash.h"

#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <time.h>

static void report_error(const char* message, const rc_hash_iterator_t* iterator)
{
    (void)iterator;
    fprintf(stderr, "%s\n", message);
}

static int hash_image(char hash[33], uint32_t console_id, const char* path)
{
    rc_hash_iterator_t iterator;
    int result;

    rc_hash_initialize_iterator(&iterator, path, NULL, 0);
    iterator.callbacks.error_message = report_error;
    result = console_id ? rc_hash_generate(hash, console_id, &iterator)
                        : rc_hash_iterate(hash, &iterator);
    rc_hash_destroy_iterator(&iterator);

    return result;
}

static long peak_rss_kib(void)
{
#ifdef __linux__
    FILE* status = fopen("/proc/self/status", "r");
    char line[128];
    long peak = -1;

    if (!status)
        return -1;

    while (fgets(line, sizeof(line), status)) {
        if (sscanf(line, "VmHWM: %ld", &peak) == 1)
            break;
    }

    fclose(status);
    return peak;
#else
    struct rusage usage;

    if (getrusage(RUSAGE_SELF, &usage) != 0)
        return -1;

#ifdef __APPLE__
    return usage.ru_maxrss / 1024;
#else
    return usage.ru_maxrss;
#endif
#endif
}

static int benchmark(uint32_t console_id, const char* path, unsigned long iterations)
{
    char expected[33], hash[33];
    struct timespec start, end;
    unsigned long iteration;
    long peak;
    long long elapsed_ns;

    if (!hash_image(expected, console_id, path))
        return 1;

    if (clock_gettime(CLOCK_MONOTONIC, &start) != 0)
        return 1;

    for (iteration = 0; iteration < iterations; ++iteration) {
        if (!hash_image(hash, console_id, path))
            return 1;

        if (strcmp(hash, expected) != 0) {
            fputs("hash changed between iterations\n", stderr);
            return 1;
        }
    }

    if (clock_gettime(CLOCK_MONOTONIC, &end) != 0)
        return 1;

    elapsed_ns = (long long)(end.tv_sec - start.tv_sec) * 1000000000LL
        + end.tv_nsec - start.tv_nsec;
    peak = peak_rss_kib();

    printf("{\"elapsed_ns\":%lld,\"iterations\":%lu,\"peak_rss_kib\":",
           elapsed_ns, iterations);

    if (peak < 0)
        fputs("null", stdout);
    else
        printf("%ld", peak);

    printf(",\"identity_md5\":\"%s\"}\n", expected);
    return 0;
}

int main(int argc, char** argv)
{
    char hash[33];
    uint32_t console_id;

    if (argc == 5 && strcmp(argv[1], "--benchmark") == 0) {
        char* end;
        unsigned long iterations;

        errno = 0;
        iterations = strtoul(argv[4], &end, 10);

        if (errno == ERANGE || argv[4][0] < '0' || argv[4][0] > '9'
            || !iterations || *end) {
            fputs("iterations must be positive\n", stderr);
            return 2;
        }

        return benchmark((uint32_t)strtoul(argv[2], NULL, 10), argv[3], iterations);
    }

    if (argc != 3) {
        fprintf(stderr, "usage: %s [--benchmark] <console-id: 0=auto|1|2|3|4|5|6|7|11|12|15|16|18|19|21|25|27|39|41> <image> [iterations]\n", argv[0]);
        return 2;
    }

    console_id = (uint32_t)strtoul(argv[1], NULL, 10);

    if (!hash_image(hash, console_id, argv[2]))
        return 1;

    puts(hash);
    return 0;
}
