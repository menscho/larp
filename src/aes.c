/* Windows CNG AES-256-GCM, single message, no padding. The transport is
   12 nonce bytes, ciphertext of the original length, then 16 tag bytes.
   BCRYPT_AUTHENTICATED_CIPHER_MODE_INFO layout from the Windows SDK. */
#define L_AES_GCM ((void *)0x1e1)
#define L_AUTH_MISMATCH ((unsigned)0xc000a002)
typedef struct {
    unsigned size, version;
    const uint8_t *nonce;
    unsigned nonce_len;
    const uint8_t *aad;
    unsigned aad_len;
    uint8_t *tag;
    unsigned tag_len;
    uint8_t *context;
    unsigned context_len, processed_aad;
    uint64_t processed_data;
    unsigned flags;
} l_auth_info;
#if defined(_WIN64)
_Static_assert(sizeof(l_auth_info)==88, "Windows x64 CNG ABI");
#endif
OS int __stdcall BCryptGenerateSymmetricKey(void *, void **, uint8_t *, unsigned, const uint8_t *, unsigned, unsigned);
OS int __stdcall BCryptDestroyKey(void *);
OS int __stdcall BCryptEncrypt(void *, const uint8_t *, unsigned, l_auth_info *, uint8_t *, unsigned, uint8_t *, unsigned, unsigned *, unsigned);
OS int __stdcall BCryptDecrypt(void *, const uint8_t *, unsigned, l_auth_info *, uint8_t *, unsigned, uint8_t *, unsigned, unsigned *, unsigned);

/* 1 success, 0 unauthenticated, -1 provider failure. Input sizes and
   ownership are checked by the generated caller before this function. */
static int l_gcm(_Bool seal, const uint8_t *key, const uint8_t *src, unsigned n,
                 const uint8_t *aad, unsigned aad_len, uint8_t *dst) {
    void *handle;
    if (BCryptGenerateSymmetricKey(L_AES_GCM, &handle, 0, 0, key, 32, 0) != 0)
        return -1;
    unsigned used = 0;
    uint8_t tag[16];
    l_auth_info info = {sizeof(l_auth_info), 1, seal ? dst : src, 12,
                        aad_len ? aad : 0, aad_len, tag, 16, 0, 0, 0, 0, 0};
    int status;
    if (seal) {
        status = BCryptGenRandom(0, dst, 12, L_SYSTEM_RNG);
        if (!status)
            status = BCryptEncrypt(handle, n ? src : 0, n, &info, 0, 0,
                                   n ? dst + 12 : 0, n, &used, 0);
        if (!status) __builtin_memcpy(dst + 12 + n, tag, 16);
    } else {
        __builtin_memcpy(tag, src + 12 + n, 16);
        status = BCryptDecrypt(handle, n ? src + 12 : 0, n, &info, 0, 0,
                               n ? dst : 0, n, &used, 0);
    }
    int cleanup = BCryptDestroyKey(handle);
    if (!status && !cleanup && used == n) return 1;
    /* No Larp expression can observe the output until authentication
       has succeeded or every potentially written byte has been cleared. */
    l_wipe(dst, seal ? n + 28 : n);
    if (!seal && !cleanup && (unsigned)status == L_AUTH_MISMATCH) return 0;
    return -1;
}
