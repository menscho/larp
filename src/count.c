/* A few compiler vector operations avoid parsing all x86 intrinsic headers
   in every translation unit. Use memcpy for possibly unaligned loads.
   Other targets and size builds retain the scalar paths. */
#if defined(__SSE2__) && !defined(LARP_SMALL)
#if defined(__AVX512BW__)
#define L_WIDTH 64
#define L_SAD __builtin_ia32_psadbw512
#elif defined(__AVX2__)
#define L_WIDTH 32
#define L_SAD __builtin_ia32_psadbw256
#else
#define L_WIDTH 16
#define L_SAD __builtin_ia32_psadbw128
#endif

typedef char l_bytes __attribute__((vector_size(L_WIDTH)));
typedef uint64_t l_lanes __attribute__((vector_size(L_WIDTH)));

static inline l_bytes l_load(const uint8_t *p) {
    l_bytes v;
    __builtin_memcpy(&v, p, sizeof(v));
    return v;
}

static inline uint64_t l_matches(l_bytes v, uint8_t key) {
#if L_WIDTH == 64
    l_bytes keys = (l_bytes){0} + (char)key;
    return __builtin_ia32_cmpb512_mask(v, keys, 0, ~0ULL);
#elif L_WIDTH == 32
    return (uint32_t)__builtin_ia32_pmovmskb256((l_bytes)(v == (char)key));
#else
    return (uint32_t)__builtin_ia32_pmovmskb128((l_bytes)(v == (char)key));
#endif
}

static inline uint64_t l_horizontal(l_lanes v) {
    uint64_t n = 0;
    for (unsigned j = 0; j < L_WIDTH/8; ++j) n += v[j];
    return n;
}
#endif

/* Windows enables the AVX2 instruction set only with OS state support.
   Small views avoid dispatch overhead. Size builds retain one scalar path. */
#if (defined(_WIN64) || defined(L_HOST_AVX2)) && defined(__x86_64__) && defined(__clang__) && L_WIDTH == 16 && !defined(LARP_SMALL)
#define L_DISPATCH
#ifdef L_HOST_AVX2
#define L_HAS_AVX2 avx2
#else
#define L_HAS_AVX2() IsProcessorFeaturePresent(40)
#endif
#if !defined(L_WINSDK) && !defined(L_HOST_AVX2)
OS int __stdcall IsProcessorFeaturePresent(unsigned);
#endif
__attribute__((target("avx2"))) static uint64_t l_scan256(const uint8_t *p,uint64_t n,uint8_t key,int count){
    typedef char bytes __attribute__((vector_size(32)));
    typedef uint64_t sums __attribute__((vector_size(32)));
    sums acc={0};
#pragma clang loop unroll_count(2)
    for(;n>=32;n-=32,p+=32){
        bytes block;
        __builtin_memcpy(&block,p,32);
        if(count)block=(bytes)(block==(char)key);
        acc+=(sums)__builtin_ia32_psadbw256(block,(bytes){0});
    }
    uint64_t total=acc[0]+acc[1]+acc[2]+acc[3];
    if(count)total/=255;
#pragma clang loop vectorize(disable) interleave(disable) unroll(disable)
    for(uint64_t i=0;i<n;++i)total+=count?p[i]==key:p[i];
    return total;
}
#endif
static uint64_t l_sum_u8(const uint8_t *p, uint64_t n) {
#ifdef L_DISPATCH
    if(n>=1024 && L_HAS_AVX2())return l_scan256(p,n,0,0);
#endif
    uint64_t result = 0;
#ifdef L_WIDTH
    l_lanes acc = {0};
    for (; n >= L_WIDTH; n -= L_WIDTH, p += L_WIDTH)
        acc += (l_lanes)L_SAD(l_load(p), (l_bytes){0});
    result = l_horizontal(acc);
#endif
#if defined(L_WIDTH) && defined(__clang__)
#pragma clang loop vectorize(disable) interleave(disable) unroll(disable)
#endif
    for (uint64_t i = 0; i < n; ++i) result += p[i];
    return result;
}

#ifdef L_HOST_AVX2
/* Keep up to 128 matches per byte before widening. Each block is loaded
   once and the four dependency chains can run in parallel. */
L_HOST_AVX2 static uint64_t l_count256(const uint8_t *p, uint64_t n, uint8_t key) {
    typedef unsigned char counts __attribute__((vector_size(32)));
    typedef uint64_t sums __attribute__((vector_size(32)));
    sums total = {0};
    while (n >= 128) {
        counts a[4] = {0};
        unsigned groups = n >= 16384 ? 128 : (unsigned)n / 128;
        n -= 128 * groups;
        do {
#pragma clang loop unroll(full)
            for (unsigned j = 0; j < 4; ++j) {
                block32 v;
                __builtin_memcpy(&v,p+32*j,32);
                a[j] -= (counts)(v == (char)key);
            }
            p += 128;
        } while (--groups);
#pragma clang loop unroll(full)
        for (unsigned j = 0; j < 4; ++j)
            total += (sums)__builtin_ia32_psadbw256((block32)a[j], (block32){0});
    }
    for (; n >= 32; p += 32, n -= 32) {
        block32 v;
        __builtin_memcpy(&v,p,32);
        total += (sums)__builtin_ia32_psadbw256((block32)((counts)(v == (char)key) & 1), (block32){0});
    }
    uint64_t result = total[0]+total[1]+total[2]+total[3];
#pragma clang loop vectorize(disable) interleave(disable) unroll(disable)
    for (uint64_t i = 0; i < n; ++i) result += p[i] == key;
    return result;
}
#endif
static uint64_t l_count_u8(const uint8_t *p, uint64_t n, uint8_t key) {
#ifdef L_HOST_AVX2
    if (n >= 128 && avx2()) return l_count256(p,n,key);
#elif defined(L_DISPATCH)
    if(n>=1024 && IsProcessorFeaturePresent(40))return l_scan256(p,n,key,1);
#endif
    uint64_t result = 0;
#if defined(L_WIDTH) && defined(__POPCNT__)
    for (; n >= L_WIDTH; n -= L_WIDTH, p += L_WIDTH)
        result += (unsigned)__builtin_popcountll(l_matches(l_load(p), key));
#elif defined(L_WIDTH)
    /* Every matching byte is 0xff. Widen immediately, divide just once. */
    l_lanes acc = {0};
    for (; n >= L_WIDTH; n -= L_WIDTH, p += L_WIDTH) {
        l_bytes mask = (l_bytes)(l_load(p) == (char)key);
        acc += (l_lanes)L_SAD(mask, (l_bytes){0});
    }
    result = l_horizontal(acc) / 255;
#endif
#if defined(L_WIDTH) && defined(__clang__)
#pragma clang loop vectorize(disable) interleave(disable) unroll(disable)
#endif
    for (uint64_t i = 0; i < n; ++i) result += p[i] == key;
    return result;
}

#ifdef L_HOST_AVX2
L_HOST_AVX2 static uint64_t find256(const uint8_t *p, uint64_t n, uint8_t key, _Bool word) {
    uint64_t i = 0;
    for (; n-i >= 32; i += 32) {
        block32 v;
        __builtin_memcpy(&v,p+i,32);
        block32 match = (block32)(v == (char)key);
        if (word) match |= (block32)((v == 9) | (v == 10) | (v == 13));
        unsigned m = (unsigned)__builtin_ia32_pmovmskb256(match);
        if (m) return i + (unsigned)__builtin_ctz(m);
    }
    for (; i < n; ++i)
        if (p[i] == key || (word && (p[i] == 9 || p[i] == 10 || p[i] == 13))) break;
    return i;
}
#endif
static uint64_t l_find_u8(const uint8_t *p, uint64_t n, uint8_t key) {
#ifdef L_HOST_AVX2
    if (n >= 32 && avx2()) return find256(p,n,key,0);
#endif
    uint64_t i = 0;
#ifdef L_WIDTH
#if L_WIDTH == 16
    /* One branch per cache line on baseline x64. Keep each byte's
       original position when combining the four 16-bit masks. */
    for (; i + 64 <= n; i += 64) {
        uint64_t hits = l_matches(l_load(p+i),key) |
            (l_matches(l_load(p+i+16),key) << 16) |
            (l_matches(l_load(p+i+32),key) << 32) |
            (l_matches(l_load(p+i+48),key) << 48);
        if (hits) return i + (unsigned)__builtin_ctzll(hits);
    }
#endif
    for (; i + L_WIDTH <= n; i += L_WIDTH) {
        uint64_t m = l_matches(l_load(p+i), key);
        if (m) return i + (unsigned)__builtin_ctzll(m);
    }
#endif
    while (i < n && p[i] != key) ++i;
    return i;
}
