/* Optional desktop services. All actions run on the message loop.
   A background worker owns its numeric argument until completion. */
#include <commctrl.h>
#include <commdlg.h>
#include <shellapi.h>
#include <uxtheme.h>
#include <dwmapi.h>
typedef struct {
    int w,h,count;
    RECT rects[64];
    HBRUSH bg; COLORREF paper,ink;int dark;
    HBITMAP images[64];
    int tray;
    uint8_t drop[4096];int bytes;
#ifdef L_THREADS
    HWND owner; HANDLE thread; l_task_fn fn; uint64_t value;
#endif
} l_context;
static l_context *l_ctx(HWND h){return (l_context *)GetWindowLongPtrW(h,DWLP_USER);}
static void l_common(void){
    INITCOMMONCONTROLSEX c={sizeof(c),ICC_WIN95_CLASSES};
    if(!InitCommonControlsEx(&c))L_TRAP("R_UI");
}
static COLORREF l_color(unsigned rgb){return RGB(rgb>>16,(rgb>>8)&255,rgb&255);}
static void l_prepare(HWND hwnd,int count,int width,int height,int themed,unsigned paper,unsigned ink){
    l_context *ctx=HeapAlloc(GetProcessHeap(),HEAP_ZERO_MEMORY,sizeof(l_context));
    if(!ctx)L_TRAP("R_UI");
    RECT rect;GetClientRect(hwnd,&rect);
    ctx->w=rect.right;ctx->h=rect.bottom;ctx->count=count;
    if(ctx->w<1||ctx->h<1)L_TRAP("R_UI");
    if(themed){
        ctx->paper=l_color(paper);ctx->ink=l_color(ink);
        ctx->bg=CreateSolidBrush(ctx->paper);
        BOOL dark=(GetRValue(ctx->paper)+GetGValue(ctx->paper)+GetBValue(ctx->paper))<384;
        ctx->dark=dark;
        DwmSetWindowAttribute(hwnd,20,&dark,sizeof(dark));
    }
    for(int i=0;i<count;++i){
        HWND h=GetDlgItem(hwnd,100+i);
        RECT *r=&ctx->rects[i];GetWindowRect(h,r);
        MapWindowPoints(0,hwnd,(POINT *)r,2);
        if(themed){
            WCHAR kind[48];GetClassNameW(h,kind,48);
            SetWindowTheme(h,L"",L"");
            if(!lstrcmpiW(kind,WC_TREEVIEWW)){
                TreeView_SetBkColor(h,ctx->paper);TreeView_SetTextColor(h,ctx->ink);
            }else if(!lstrcmpiW(kind,WC_LISTVIEWW)){
                ListView_SetBkColor(h,ctx->paper);ListView_SetTextBkColor(h,ctx->paper);ListView_SetTextColor(h,ctx->ink);
                ListView_SetExtendedListViewStyle(h,LVS_EX_FULLROWSELECT|LVS_EX_DOUBLEBUFFER);
                SetWindowTheme(ListView_GetHeader(h),L"Explorer",0);
            }else if(!lstrcmpiW(kind,PROGRESS_CLASSW)){
                SendMessageW(h,PBM_SETBKCOLOR,0,ctx->dark?RGB(48,66,85):RGB(218,229,238));
                SendMessageW(h,PBM_SETBARCOLOR,0,ctx->dark?RGB(68,204,184):RGB(0,122,111));
            }else if(!lstrcmpiW(kind,L"Button")){
                SendMessageW(h,BM_SETSTYLE,BS_OWNERDRAW,TRUE);
            }
        }
    }
    SetWindowLongPtrW(hwnd,DWLP_USER,(LONG_PTR)ctx);
    if(width)SetWindowPos(hwnd,0,0,0,width,height,SWP_NOMOVE|SWP_NOZORDER|SWP_NOACTIVATE);
}
static void l_tray(HWND hwnd,const WCHAR *s){
    NOTIFYICONDATAW n={0};n.cbSize=sizeof(n);n.hWnd=hwnd;n.uID=1;
    n.uFlags=NIF_MESSAGE|NIF_ICON|NIF_TIP;n.uCallbackMessage=WM_APP+4;n.hIcon=LoadIconW(0,IDI_APPLICATION);
    for(int i=0;s[i]&&i<127;i++)n.szTip[i]=s[i];
    l_ctx(hwnd)->tray=Shell_NotifyIconW(NIM_ADD,&n);
}
static void l_dispose(HWND hwnd){
    l_context *ctx=l_ctx(hwnd);
    if(!ctx)return;
    if(ctx->tray){
        NOTIFYICONDATAW n={0};n.cbSize=sizeof(n);n.hWnd=hwnd;n.uID=1;Shell_NotifyIconW(NIM_DELETE,&n);
    }
#ifdef L_THREADS
    if(ctx->thread){WaitForSingleObject(ctx->thread,INFINITE);CloseHandle(ctx->thread);}
#endif
    SetWindowLongPtrW(hwnd,DWLP_USER,0);
    if(ctx->bg)DeleteObject(ctx->bg);
    for(int i=0;i<ctx->count;i++)if(ctx->images[i])DeleteObject(ctx->images[i]);
    HeapFree(GetProcessHeap(),0,ctx);
}
static intptr_t l_hook(HWND h,unsigned msg,uintptr_t w,intptr_t l){
    l_context *c=l_ctx(h);if(!c)return 0;
    if(msg==WM_CTLCOLORDLG && c->bg)return (intptr_t)c->bg;
    if(c->bg&&(msg==WM_CTLCOLORSTATIC||msg==WM_CTLCOLOREDIT||msg==WM_CTLCOLORLISTBOX||msg==WM_CTLCOLORBTN)){
        SetBkColor((HDC)w,c->paper);SetTextColor((HDC)w,c->ink);return (intptr_t)c->bg;
    }
    if(msg==WM_DRAWITEM && c->bg && l){
        DRAWITEMSTRUCT *d=(DRAWITEMSTRUCT*)l;
        if(d->CtlType==ODT_BUTTON){
            WCHAR caption[1025];GetWindowTextW(d->hwndItem,caption,1025);
            COLORREF button=c->dark?RGB(47,73,93):RGB(211,229,243);
            SetDCBrushColor(d->hDC,(d->itemState&ODS_SELECTED)?RGB(12,132,126):button);
            FillRect(d->hDC,&d->rcItem,GetStockObject(DC_BRUSH));
            SetTextColor(d->hDC,c->ink);SetBkMode(d->hDC,TRANSPARENT);
            HFONT font=(HFONT)SendMessageW(d->hwndItem,WM_GETFONT,0,0);
            HGDIOBJ old=SelectObject(d->hDC,font);
            DrawTextW(d->hDC,caption,-1,&d->rcItem,DT_CENTER|DT_VCENTER|DT_SINGLELINE|DT_END_ELLIPSIS);
            SelectObject(d->hDC,old);
            if(d->itemState&ODS_FOCUS)DrawFocusRect(d->hDC,&d->rcItem);
            return 1;
        }
    }
    if(msg==WM_GETMINMAXINFO && l){
        MINMAXINFO *limit=(MINMAXINFO*)l;
        limit->ptMinTrackSize.x=280;
        limit->ptMinTrackSize.y=c->h+40;
        return 1;
    }
    if(msg==WM_SIZE){
        if(w==SIZE_MINIMIZED){if(c->tray)ShowWindow(h,SW_HIDE);return 1;}
        int width=LOWORD(l),height=HIWORD(l);
        for(int i=0;i<c->count;++i){
            RECT r=c->rects[i];int x=r.left*width/c->w,y=r.top*height/c->h;
            int tall=r.bottom-r.top;
            if(tall>48)tall=r.bottom*height/c->h-y;
            MoveWindow(GetDlgItem(h,100+i),x,y,r.right*width/c->w-x,tall,1);
        }
        return 1;
    }
    if(msg==WM_APP+4 && (l==WM_LBUTTONUP||l==WM_RBUTTONUP)){
        ShowWindow(h,SW_RESTORE);SetForegroundWindow(h);return 1;
    }
    if(msg==WM_TIMER&&w==17){l_notify(h,2);return 1;}
    /* Accelerators also use high word 1. Only controls have a child HWND.
       IDs below 100 are reserved for the message loop. */
    if(msg==WM_COMMAND&&l&&HIWORD(w)==LBN_SELCHANGE&&LOWORD(w)>=100){
        l_notify(h,LOWORD(w));return 1;
    }
    if(msg==WM_NOTIFY&&l){
        NMHDR *m=(NMHDR *)l;
        if((unsigned)m->idFrom>=100 &&
           (m->code==TCN_SELCHANGE||m->code==TVN_SELCHANGEDW||m->code==NM_CLICK))
            l_notify(h,(unsigned)m->idFrom);
    }
    if(msg==WM_DROPFILES){
        WCHAR path[1025];HDROP d=(HDROP)w;
        UINT len=DragQueryFileW(d,0,0,0);
        if(len&&len<=1024&&DragQueryFileW(d,0,path,1025)==len){
            c->bytes=WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,path,len,(char*)c->drop,sizeof(c->drop),0,0);
            if(c->bytes)l_notify(h,3);
        }
        DragFinish(d);return 1;
    }
    return 0;
}
static uint64_t l_picker(HWND h,int save,uint8_t *dst,uint64_t cap){
    WCHAR path[1025];path[0]=0;
    OPENFILENAMEW p={0};
    p.lStructSize=sizeof(p);p.hwndOwner=h;p.lpstrFile=path;p.nMaxFile=1025;
    p.Flags=OFN_EXPLORER|OFN_NOCHANGEDIR|OFN_PATHMUSTEXIST|(save?OFN_OVERWRITEPROMPT:OFN_FILEMUSTEXIST);
    if(!(save?GetSaveFileNameW(&p):GetOpenFileNameW(&p)))return 0;
    int len=0;while(path[len])len++;
    if(!cap)L_TRAP("R_BOUNDS");
    int n=WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,path,len,(char*)dst,(int)cap,0,0);
    if(!n)L_TRAP("R_BOUNDS");
    return n;
}
static void l_bitmap(HWND h,int id,const WCHAR *file){
    HBITMAP bitmap=LoadImageW(0,file,IMAGE_BITMAP,0,0,LR_LOADFROMFILE|LR_CREATEDIBSECTION);
    if(!bitmap)L_TRAP("R_IMAGE");
    l_ctx(h)->images[id-100]=bitmap;
    SendDlgItemMessageW(h,id,STM_SETIMAGE,IMAGE_BITMAP,(LPARAM)bitmap);
}
static void l_item(HWND h,int id,int type,int i,int col,const WCHAR *s){
    HWND w=GetDlgItem(h,id);
    if(type==0)SendMessageW(w,LB_ADDSTRING,0,(LPARAM)s);
    if(type==1){
        TCITEMW item={0};item.mask=TCIF_TEXT;item.pszText=(WCHAR*)s;
        SendMessageW(w,TCM_INSERTITEMW,i,(LPARAM)&item);
    }
    if(type==2){
        TVINSERTSTRUCTW t={0};
        t.hParent=i?TreeView_GetRoot(w):TVI_ROOT;t.hInsertAfter=TVI_LAST;
        t.item.mask=TVIF_TEXT|TVIF_PARAM;t.item.pszText=(WCHAR*)s;t.item.lParam=i;
        SendMessageW(w,TVM_INSERTITEMW,0,(LPARAM)&t);
        if(i)TreeView_Expand(w,t.hParent,TVE_EXPAND);
    }
    if(type==3){
        if(!i){
            LVCOLUMNW field={0};field.mask=LVCF_TEXT|LVCF_WIDTH;field.pszText=(WCHAR*)s;field.cx=144;
            SendMessageW(w,LVM_INSERTCOLUMNW,col,(LPARAM)&field);
        }else{
            LVITEMW row={0};row.mask=LVIF_TEXT;row.pszText=(WCHAR*)s;row.iItem=i-1;row.iSubItem=col;
            SendMessageW(w,col?LVM_SETITEMW:LVM_INSERTITEMW,0,(LPARAM)&row);
        }
    }
}
static uint64_t l_selection(HWND h,int id,int type){
    HWND w=GetDlgItem(h,id);
    if(type==0)return (uint64_t)SendMessageW(w,LB_GETCURSEL,0,0);
    if(type==1)return (uint64_t)SendMessageW(w,TCM_GETCURSEL,0,0);
    if(type==2){
        TVITEMW t={0};t.mask=TVIF_PARAM;t.hItem=TreeView_GetSelection(w);
        return t.hItem&&TreeView_GetItem(w,&t)?(uint64_t)t.lParam:UINT64_MAX;
    }
    return (uint64_t)(int)ListView_GetNextItem(w,-1,LVNI_SELECTED);
}
static uint64_t l_ram(void){
    MEMORYSTATUSEX m={0};m.dwLength=sizeof(m);
    if(!GlobalMemoryStatusEx(&m))L_TRAP("R_UI");
    return m.dwMemoryLoad;
}
static uint64_t l_ticks(FILETIME t){return ((uint64_t)t.dwHighDateTime<<32)|t.dwLowDateTime;}
static uint64_t l_cpu(void){
    static uint64_t last_idle,last_total,last;
    FILETIME idle,kernel,user;
    if(!GetSystemTimes(&idle,&kernel,&user))L_TRAP("R_UI");
    uint64_t total=l_ticks(kernel)+l_ticks(user),rest=l_ticks(idle);
    if(last_total&&total>last_total){
        uint64_t gap=total-last_total,free=rest-last_idle;
        last=free>=gap?0:100*(gap-free)/gap;
    }
    last_total=total;last_idle=rest;return last;
}
#ifdef L_THREADS
static DWORD WINAPI l_background(void *data){
    l_context *c=data;
    c->value=c->fn(c->value);
    l_notify(c->owner,4);
    return 0;
}
static _Bool l_launch(HWND h,l_task_fn fn,uint64_t v){
    l_context *c=l_ctx(h);
    if(c->thread)return 0;
    c->fn=fn;c->value=v;c->owner=h;
    c->thread=CreateThread(0,0,l_background,c,0,0);
    return c->thread!=0;
}
static uint64_t l_receive(HWND h){
    l_context *c=l_ctx(h);
    if(!c->thread||WaitForSingleObject(c->thread,INFINITE)!=WAIT_OBJECT_0)L_TRAP("R_TASK");
    CloseHandle(c->thread);c->thread=0;return c->value;
}
#endif
static HWND l_next_any(HWND *windows,int n,unsigned *event){
    MSG m;
    for(;;){
        int ok=GetMessageW(&m,0,0,0);
        if(ok<0)L_TRAP("R_UI");
        if(!ok)return 0;
        int handled=0;
        for(int i=0;i<n;++i){
            HWND h=windows[i];if(!h)continue;
            if(l_event(h,&m)){*event=(unsigned)m.wParam;return h;}
            if(IsDialogMessageW(h,&m)){handled=1;break;}
        }
        if(!handled){TranslateMessage(&m);DispatchMessageW(&m);}
    }
}
