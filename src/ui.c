/* Win32 modeless dialogs. The template is read-only program data. Only
   dispatch actions from the Larp loop, never recursively from a callback. */
#ifndef _WIN32
#error Native windows require Windows
#endif
typedef uint16_t l_wchar;
#ifdef L_WINSDK
typedef MSG l_msg;
#define L_WPARAM wParam
#define L_LPARAM lParam
#define L_HWND hwnd
typedef HWND l_hwnd;
#else
typedef struct {
    void *window;
    unsigned message;
    uintptr_t w;
    intptr_t l;
    unsigned time;
    int x, y;
    unsigned private_data;
} l_msg;
#define L_WPARAM w
#define L_LPARAM l
#define L_HWND window
typedef void *l_hwnd;

typedef intptr_t (__stdcall *l_proc)(void *, unsigned, uintptr_t, intptr_t);
OS void *__stdcall GetModuleHandleW(const l_wchar *);
OS void *__stdcall CreateDialogIndirectParamW(void *, const void *, void *, l_proc, intptr_t);
OS int __stdcall SetProcessDpiAwarenessContext(void *);
OS int __stdcall ShowWindow(void *, int);
OS int __stdcall DestroyWindow(void *);
OS int __stdcall IsDialogMessageW(void *, l_msg *);
OS int __stdcall GetMessageW(l_msg *, void *, unsigned, unsigned);
OS int __stdcall TranslateMessage(const l_msg *);
OS intptr_t __stdcall DispatchMessageW(const l_msg *);
OS int __stdcall PostMessageW(void *, unsigned, uintptr_t, intptr_t);
OS int __stdcall SetDlgItemTextW(void *, int, const l_wchar *);
OS unsigned __stdcall GetDlgItemTextW(void *, int, l_wchar *, int);
OS intptr_t __stdcall SendDlgItemMessageW(void *, int, unsigned, uintptr_t, intptr_t);
OS int __stdcall WideCharToMultiByte(unsigned, unsigned, const l_wchar *, int, char *, int, const char *, int *);

#endif

enum { L_WM_CLOSE = 16, L_WM_INITDIALOG = 272, L_WM_COMMAND = 273,
       L_EVENT = 0x8001, L_LIMITTEXT = 0xc5, L_TEXTLENGTH = 14 };

static void l_notify(void *h, unsigned action) {
    if (!PostMessageW(h, L_EVENT, action, (intptr_t)h)) L_TRAP("R_UI");
}

/* An unrelated WM_APP+1 with zero parameters must not mean close. */
static _Bool l_event(l_hwnd h, const l_msg *m) {
    return m->L_HWND == h && m->message == L_EVENT && m->L_LPARAM == (intptr_t)h;
}

#ifdef L_DESKTOP
static intptr_t l_hook(HWND,unsigned,uintptr_t,intptr_t);
#endif
static intptr_t __stdcall l_dialog(l_hwnd h, unsigned msg, uintptr_t w, intptr_t l) {
#ifdef L_DESKTOP
    intptr_t handled=l_hook(h,msg,w,l);
    if(handled)return handled;
#endif
    if (msg == L_WM_INITDIALOG) return 1;
    if (msg == L_WM_CLOSE) { l_notify(h, 0); return 1; }
    if (msg == L_WM_COMMAND && !(w >> 16)) {
        if (w == 2) { l_notify(h, 0); return 1; } /* Escape */
        if (l && w >= 100) { l_notify(h, (unsigned)w); return 1; }
    }
    return 0;
}

static void *l_open(const uint16_t *layout) {
    void *h = CreateDialogIndirectParamW(GetModuleHandleW(0), (const void*)layout, 0, l_dialog, 0);
    if (!h) L_TRAP("R_UI");
    return h;
}

static unsigned l_next_event(void *h) {
    l_msg event;
    for (;;) {
        int ok = GetMessageW(&event, 0, 0, 0);
        if (ok < 0) L_TRAP("R_UI");
        if (!ok) return 0;
        if (l_event(h, &event)) return (unsigned)event.L_WPARAM;
        if (!IsDialogMessageW(h, &event)) {
            TranslateMessage(&event);
            DispatchMessageW(&event);
        }
    }
}

static void l_show(void *h, int id, const l_wchar *text) {
    if (!SetDlgItemTextW(h,id,text)) L_TRAP("R_UI");
}
static void l_show_int(void *h, int id, uint64_t n, _Bool negative) {
    l_wchar text[22];
    l_wchar *p = text + 21;
    *p = 0;
    if (negative) n = 0ULL - n;
    do { *--p = (l_wchar)('0' + n % 10); n /= 10; } while (n);
    if (negative) *--p = '-';
    l_show(h,id,p);
}

static void l_show_hex(void *h, int id, const uint8_t *p, uint64_t n) {
    l_wchar text[257];
    if (n > 128) L_TRAP("R_BOUNDS");
    for (unsigned i=0; i<n; ++i) {
        text[2*i] = (l_wchar)l_hex_chars[p[i] >> 4];
        text[2*i+1] = (l_wchar)l_hex_chars[p[i] & 15];
    }
    text[2*n]=0;
    l_show(h,id,text);
}

/* Never silently hash or process a truncated edit. The input control and
   this scratch array both have the same maximum of 1024 UTF-16 code units. */
static __attribute__((noinline)) uint64_t l_read_text(void *h, int id, uint8_t *dst, uint64_t capacity) {
    l_wchar text[1025];
    intptr_t expected = SendDlgItemMessageW(h,id,L_TEXTLENGTH,0,0);
    if (expected < 0 || expected > 1024) L_TRAP("R_UI");
    unsigned n = GetDlgItemTextW(h,id,text,1025);
    if (n != (unsigned)expected) L_TRAP("R_UI");
    if (!n) return 0;
    int bytes = WideCharToMultiByte(65001,0x80,text,(int)n,0,0,0,0);
    if (!bytes) L_TRAP("R_UI");
    if ((uint64_t)bytes > capacity) L_TRAP("R_BOUNDS");
    if (WideCharToMultiByte(65001,0x80,text,(int)n,(char *)dst,bytes,0,0) != bytes) L_TRAP("R_UI");
    return (uint64_t)bytes;
}
