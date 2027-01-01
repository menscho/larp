/* Command-line arguments as UTF-8 views, without the program name. */
#ifdef _WIN32
#ifndef L_WINSDK
OS const uint16_t * __stdcall GetCommandLineW(void);
#endif
/* A command line has fewer than 32768 units. The split follows the rules that
   Microsoft's C runtime documents: 2n backslashes before a quote stand for n. */
static uint8_t l_argtext[98304];
static uint32_t l_argend[16384];
static uint32_t l_argc;
static void l_split_args(const uint16_t *p) {
    uint32_t out = 0;
    _Bool quoted = 0;
    for (; *p && (quoted || (*p != ' ' && *p != '\t')); ++p) quoted ^= *p == '"';
    for (;;) {
        while (*p == ' ' || *p == '\t') ++p;
        if (!*p) return;
        quoted = 0;
        for (;;) {
            uint32_t slashes = 0, c;
            for (; *p == '\\'; ++p) ++slashes;
            if (*p == '"') {
                for (uint32_t i = slashes / 2; i; --i) l_argtext[out++] = '\\';
                if (slashes & 1) { l_argtext[out++] = '"'; ++p; continue; }
                ++p;
                if (quoted && *p == '"') { l_argtext[out++] = '"'; ++p; }
                else quoted = !quoted;
                continue;
            }
            for (; slashes; --slashes) l_argtext[out++] = '\\';
            c = *p;
            if (!c || (!quoted && (c == ' ' || c == '\t'))) break;
            ++p;
            if (c >> 11 == 27) {
                if (c < 0xdc00 && *p >> 10 == 55) c = 0x10000 + ((c & 1023) << 10 | (*p++ & 1023));
                else c = 0xfffd;
            }
            if (c < 128) l_argtext[out++] = (uint8_t)c;
            else {
                const unsigned more = c < 2048 ? 1 : c < 65536 ? 2 : 3;
                l_argtext[out++] = (uint8_t)((0xff00 >> (more + 1)) | c >> 6 * more);
                for (unsigned i = more; i--;) l_argtext[out++] = (uint8_t)(128 | (c >> 6 * i & 63));
            }
        }
        l_argend[l_argc++] = out;
    }
}
static inline void l_args_init(void) { l_split_args((const uint16_t *)GetCommandLineW()); }
static inline uint64_t l_arg_count(void) { return l_argc; }
static inline const uint8_t *l_arg(uint64_t i, uint64_t *n) {
    const uint32_t at = i ? l_argend[i - 1] : 0;
    *n = l_argend[i] - at;
    return l_argtext + at;
}
#else
static int l_argc;
static char **l_argv;
static inline uint64_t l_arg_count(void) { return l_argc > 1 ? (uint64_t)l_argc - 1 : 0; }
static inline const uint8_t *l_arg(uint64_t i, uint64_t *n) {
    const char *s = l_argv[i + 1];
    for (*n = 0; s[*n]; ++*n) {}
    return (const uint8_t *)s;
}
#endif
