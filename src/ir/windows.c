/* Windows SDK services, linked by reachable section. */
#define L_WINSDK
#define L_FILES
#define L_THREADS
#define L_VAULT
#define L_SQL
#define L_NET
#define L_PACK
#include "../runtime.c"
/* The MinGW compression header omits dllimport. */
#include <compressapi.h>
#define IMPORT(f) OS __typeof__(f) f
IMPORT(CreateCompressor);
IMPORT(CreateDecompressor);
IMPORT(Compress);
IMPORT(Decompress);
IMPORT(CloseCompressor);
IMPORT(CloseDecompressor);
__declspec(noreturn) void host_trap(const uint8_t *, uint64_t);
#undef L_TRAP
#define L_TRAP(msg) host_trap((const uint8_t *)msg "\n", sizeof(msg))
#include "../services.c"

uint64_t win_key_save(WCHAR *id, const uint8_t *p, uint64_t n) {
    return l_key_save(id,p,n);
}
uint64_t win_key_load(WCHAR *id, uint8_t *p, uint64_t n) {
    return l_key_load(id,p,n);
}
uint64_t win_key_remove(WCHAR *id) {
    return CredDeleteW(id,CRED_TYPE_GENERIC,0) != 0;
}

uint64_t win_parallel(l_task_fn fn, uint64_t lo, uint64_t hi, unsigned count) {
    return l_parallel(fn,lo,hi,count);
}

int64_t win_sql(const char *file, const char *sql, int bind, int64_t arg) {
    return l_sql(file,sql,bind,arg);
}
#define L_JSON
#include "../text.c"

uint64_t win_json_valid(const uint8_t *p, uint64_t n) {
    return l_parse_json(p,n,0,0,0,0) != UINT64_MAX;
}
uint64_t win_json_get(const uint8_t *p, uint64_t n, const uint8_t *key, uint64_t size,
                      uint8_t *out, uint64_t cap) {
    return l_parse_json(p,n,key,size,out,cap);
}
uint64_t win_json_quote(const uint8_t *p, uint64_t n, uint8_t *out, uint64_t cap) {
    return l_quote(p,n,out,cap);
}
uint64_t win_json_unquote(const uint8_t *p, uint64_t n, uint8_t *out, uint64_t cap) {
    return l_unquote(p,n,out,cap);
}

uint64_t win_get(const WCHAR *host, unsigned port, const WCHAR *path, int tls, uint8_t *out, uint64_t cap) {
    return l_get_url(host,port,path,tls,out,cap);
}

uint64_t win_pack(int unpack, const uint8_t *p, uint64_t n, uint8_t *out, uint64_t cap) {
    return l_pack(unpack,p,n,out,cap);
}

uint64_t win_file_read(const uint8_t *p, uint64_t n, uint8_t *dst, uint64_t cap) {
    return l_file_read(p,n,dst,cap);
}
uint64_t win_file_write(const uint8_t *p, uint64_t n, const uint8_t *src, uint64_t size) {
    return l_file_write(p,n,src,size);
}
uint64_t win_dir_create(const uint8_t *p, uint64_t n) {
    return l_dir_create(p,n);
}
uint64_t win_dir_list(const uint8_t *p, uint64_t n, uint8_t *dst, uint64_t cap) {
    return l_dir_list(p,n,dst,cap);
}
