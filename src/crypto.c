/* Windows CNG. The algorithm pseudo-handles are defined by bcrypt.h
   on Windows 10+. Larp checks the destination length and disjointness. */
#ifndef _WIN32
#error CNG operations require Windows
#endif
#define L_SHA256 ((void *)0x41)
#define L_HMAC_SHA256 ((void *)0xb1)
#define L_SYSTEM_RNG 2U
OS int __stdcall BCryptGenRandom(void *, uint8_t *, unsigned, unsigned);
OS int __stdcall BCryptHash(void *, const uint8_t *, unsigned, const uint8_t *, unsigned, uint8_t *, unsigned);
OS int __stdcall BCryptCreateHash(void *, void **, uint8_t *, unsigned, const uint8_t *, unsigned, unsigned);
OS int __stdcall BCryptHashData(void *, const uint8_t *, unsigned, unsigned);
OS int __stdcall BCryptFinishHash(void *, uint8_t *, unsigned, unsigned);
OS int __stdcall BCryptDestroyHash(void *);

static _Bool l_hash_input(void *alg, const uint8_t *key, unsigned key_size,
                          uint8_t *scratch, unsigned capacity, uint8_t *out) {
    void *hash;
    if (BCryptCreateHash(alg, &hash, 0, 0, key, key_size, 0) != 0) return 0;
    int status;
    for (;;) {
        unsigned n = (unsigned)l_read(scratch, capacity);
        if (!n) {
            status = BCryptFinishHash(hash, out, 32, 0);
            break;
        }
        status = BCryptHashData(hash, scratch, n, 0);
        if (status != 0) break;
    }
    return BCryptDestroyHash(hash) == 0 && status == 0;
}
