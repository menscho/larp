#include "../src/runtime.c"
static uint64_t steps(uint64_t x) {
    uint64_t n = 0;
    while (x > 1) {
        x = (x & 1) == 0 ? x >> 1 : x * 3 + 1;
        n++;
    }
    return n;
}
static int32_t l_entry(void) {
    uint64_t result = 0;
    for (uint64_t i = 1; i < 1000001; i++) result += steps(i);
    l_print_u(result);
    return 0;
}
#include "entry.h"
