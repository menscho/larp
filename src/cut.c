/* The i-th piece of a text between separator bytes, or the i-th word if the
   separator is not a byte. An index past the last piece gives an empty view. */
static const uint8_t *l_cut(const uint8_t *p, uint64_t n, unsigned sep, uint64_t i, uint64_t *size) {
    const uint8_t *const end = p + n;
    const _Bool words = sep > 255;
#ifdef L_HOST_AVX2
    /* Reuse the separators in a block across adjacent fields. Resume at
       the start of the unfinished field when it spans the block. */
    if (n >= 16) {
        l_bytes v = l_load(p);
        l_bytes mask = words ? (l_bytes)((v == ' ') | (v == 9) | (v == 10) | (v == 13))
                             : (l_bytes)(v == (char)sep);
        unsigned marks = (unsigned)__builtin_ia32_pmovmskb128(mask);
        unsigned start = 0;
        while (marks) {
            unsigned next = (unsigned)__builtin_ctz(marks);
            if (!words || start != next) {
                if (!i) {
                    *size = next - start;
                    return p + start;
                }
                --i;
            }
            start = next + 1;
            marks &= marks - 1;
        }
        p += start;
    }
#endif
#define L_END(c) (words ? (c) == ' ' || (c) == '\t' || (c) == '\r' || (c) == '\n' : (c) == sep)
    for (;; --i) {
        while (words && p < end && L_END(*p)) ++p;
        const uint8_t *q = p;
        while (q < end && !L_END(*q)) ++q;
        if (!i || q == end) {
            *size = i ? 0 : (uint64_t)(q - p);
            return i ? end : p;
        }
        p = q + 1;
    }
#undef L_END
}
