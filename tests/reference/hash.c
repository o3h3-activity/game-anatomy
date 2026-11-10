/* Stock rcheevos file/CD readers: no project code or fixture callbacks. */
#include "rc_hash.h"

#include <stdio.h>
#include <stdlib.h>

static void report_error(const char* message, const rc_hash_iterator_t* iterator)
{
    (void)iterator;
    fprintf(stderr, "%s\n", message);
}

int main(int argc, char** argv)
{
    char hash[33];
    rc_hash_iterator_t iterator;
    int result;
    uint32_t console_id;

    if (argc != 3) {
        fprintf(stderr, "usage: %s <console-id: 0=auto|3|7|12|18|21|41> <image>\n", argv[0]);
        return 2;
    }

    rc_hash_initialize_iterator(&iterator, argv[2], NULL, 0);
    iterator.callbacks.error_message = report_error;
    console_id = (uint32_t)strtoul(argv[1], NULL, 10);

    result = console_id ? rc_hash_generate(hash, console_id, &iterator)
                        : rc_hash_iterate(hash, &iterator);

    rc_hash_destroy_iterator(&iterator);

    if (!result)
        return 1;

    puts(hash);

    return 0;
}
