#include "../src/runtime.c"
static uint64_t count(const uint8_t *chunk, uint64_t used) {
    uint64_t n = 0;
    for (uint64_t i = 0; i < used; i++) n += chunk[i] == 10;
    return n;
}
static int32_t l_entry(void) {
    static uint8_t chunk[65536];
    uint64_t n = 0;
    for (;;) {
        uint64_t used = l_read(chunk, sizeof chunk);
        if (!used) break;
        n += count(chunk, used);
    }
    l_print_u(n);
    return 0;
}
#include "entry.h"
