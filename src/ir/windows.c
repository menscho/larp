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

#define L_DESKTOP
#include "../hex.c"
#include "../ui.c"
#include <commctrl.h>
IMPORT(SetWindowSubclass);
IMPORT(RemoveWindowSubclass);
IMPORT(DefSubclassProc);
IMPORT(GetSystemTimes);
#include "../desktop.c"
#include <d2d1.h>
IMPORT(D2D1CreateFactory);
#include "../canvas.c"

/* The checker allows only one active message loop, with up to 16 windows. */
static HWND panels[16];
static unsigned count;
void win_common(void) { l_common(); count=0; }
HWND win_app(const uint16_t *layout, int w, int h, int themed, unsigned paper, unsigned ink) {
    HWND panel=l_open(layout);
    l_prepare(panel,layout[4],w,h,themed,paper,ink);
    panels[count++]=panel;
    return panel;
}
void win_start(void) {
    for(unsigned i=0;i<count;i++){
        l_notify(panels[i],1);
        ShowWindow(panels[i],1);
    }
}
static void dispose(unsigned i) {
    if(panels[i]){
        l_dispose(panels[i]);
        DestroyWindow(panels[i]);
        panels[i]=0;
    }
}
uint64_t win_event(void) {
    for(;;){
        unsigned i=0,event;
        while(i<count && !panels[i])++i;
        if(i==count)return 0;
        HWND h=l_next_any(panels,count,&event);
        if(!h){
            for(i=0;i<count;i++)dispose(i);
            return 0;
        }
        for(i=0;i<count && panels[i]!=h;i++){}
        if(event)return ((uint64_t)i<<32)|event;
        dispose(i);
    }
}
void win_tray(HWND h, const WCHAR *s) { l_tray(h,s); }
void win_item(HWND h, int id, int kind, int i, int col, const WCHAR *s) { l_item(h,id,kind,i,col,s); }
void win_bitmap(HWND h, int id, const WCHAR *path) { l_bitmap(h,id,path); }
void win_canvas(HWND h, int id, const l_shape *scene) { l_canvas(h,id,scene); }
void win_timer(HWND h, unsigned ms) { if(!SetTimer(h,17,ms,0))L_TRAP("R_UI"); }
void win_accept(HWND h) { DragAcceptFiles(h,1); }
uint8_t *win_drop(HWND h) { return l_ctx(h)->drop; }
uint64_t win_bytes(HWND h) { return l_ctx(h)->bytes; }
uint64_t win_receive(HWND h) { return l_receive(h); }
uint64_t win_launch(l_task_fn fn, HWND h, uint64_t value) { return l_launch(h,fn,value); }
uint64_t win_selection(HWND h, int id, int kind) { return l_selection(h,id,kind); }
uint64_t win_picker(HWND h, int save, uint8_t *p, uint64_t cap) { return l_picker(h,save,p,cap); }
uint64_t win_cpu(void) { return l_cpu(); }
uint64_t win_ram(void) { return l_ram(); }
void win_meter(HWND h, int id, uint64_t value) { SendDlgItemMessageW(h,id,PBM_SETPOS,value,0); }
