/* Direct2D chooses a hardware target where available. All geometry is
   expressed in device-independent units and only redrawn on WM_PAINT. */
#include <d2d1.h>
typedef struct {int kind; float a,b,c,d;unsigned rgb;} l_shape;
typedef struct {
    const l_shape *scene;
    ID2D1Factory *factory;
    ID2D1HwndRenderTarget *target;
} l_graphics;
/* Printers and off-screen capture DCs do not see a GPU swap chain. */
static void l_print_scene(HWND h,HDC dc,const l_shape *scene){
    RECT r;GetClientRect(h,&r);
    HGDIOBJ pen=SelectObject(dc,GetStockObject(DC_PEN)),brush=SelectObject(dc,GetStockObject(DC_BRUSH));
    SetDCBrushColor(dc,RGB(19,26,36));FillRect(dc,&r,GetStockObject(DC_BRUSH));
    for(const l_shape *p=scene;p->kind;p++){
        SetDCPenColor(dc,l_color(p->rgb));SetDCBrushColor(dc,l_color(p->rgb));
        if(p->kind==1){MoveToEx(dc,p->a,p->b,0);LineTo(dc,p->c,p->d);}
        else if(p->kind==2)Rectangle(dc,p->a,p->b,p->c,p->d);
        else Ellipse(dc,p->a-p->c,p->b-p->d,p->a+p->c,p->b+p->d);
    }
    SelectObject(dc,pen);SelectObject(dc,brush);
}
static void l_paint(HWND h,HDC dc,l_graphics *g){
    const l_shape *scene=g->scene;
    static const GUID iid={0x06152247,0x6f50,0x465a,{0x92,0x45,0x11,0x8b,0xfd,0x3b,0x60,0x07}};
    if(!g->factory && FAILED(D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED,&iid,0,(void**)&g->factory))){
        l_print_scene(h,dc,scene);return;
    }
    ID2D1Factory *f=g->factory;
    RECT rect;GetClientRect(h,&rect);
    D2D1_RENDER_TARGET_PROPERTIES prop={0};
    D2D1_HWND_RENDER_TARGET_PROPERTIES win={h,{rect.right,rect.bottom},D2D1_PRESENT_OPTIONS_NONE};
    if(rect.right<=0||rect.bottom<=0)return;
    if(!g->target && FAILED(ID2D1Factory_CreateHwndRenderTarget(f,&prop,&win,&g->target))){
        l_print_scene(h,dc,scene);return;
    }
    ID2D1HwndRenderTarget *target=g->target;
    {
        ID2D1HwndRenderTarget_BeginDraw(target);
        D2D1_COLOR_F bg={0.075f,0.10f,0.14f,1};
        ID2D1HwndRenderTarget_Clear(target,&bg);
        for(const l_shape *p=scene;p->kind;p++){
            D2D1_COLOR_F color={(p->rgb>>16)/255.f,((p->rgb>>8)&255)/255.f,(p->rgb&255)/255.f,1};
            ID2D1SolidColorBrush *brush=0;
            if(FAILED(ID2D1HwndRenderTarget_CreateSolidColorBrush(target,&color,0,&brush)))continue;
            ID2D1Brush *b=(ID2D1Brush*)brush;
            if(p->kind==1){
                D2D1_POINT_2F a={p->a,p->b},z={p->c,p->d};
                ID2D1HwndRenderTarget_DrawLine(target,a,z,b,2.0f,0);
            }else if(p->kind==2){
                D2D1_RECT_F r={p->a,p->b,p->c,p->d};
                ID2D1HwndRenderTarget_FillRectangle(target,&r,b);
            }else{
                D2D1_ELLIPSE e={{p->a,p->b},p->c,p->d};
                ID2D1HwndRenderTarget_FillEllipse(target,&e,b);
            }
            ID2D1SolidColorBrush_Release(brush);
        }
        HRESULT hr=ID2D1HwndRenderTarget_EndDraw(target,0,0);
        if(FAILED(hr)){ID2D1HwndRenderTarget_Release(target);g->target=0;l_print_scene(h,dc,scene);}
    }
}
static LRESULT CALLBACK l_drawing(HWND h,UINT m,WPARAM w,LPARAM l,UINT_PTR id,DWORD_PTR data){
    l_graphics *g=(l_graphics*)data;
    if(m==WM_PRINT||m==WM_PRINTCLIENT){l_print_scene(h,(HDC)w,g->scene);return 0;}
    if(m==WM_SIZE && g->target){
        ID2D1HwndRenderTarget_Release(g->target);g->target=0;
        InvalidateRect(h,0,FALSE);
    }
    if(m==WM_PAINT){
        PAINTSTRUCT ps;BeginPaint(h,&ps);
        /* PrintWindow can redirect WM_PAINT to a DC without sending
           WM_PRINTCLIENT. Supply a backing image for static canvases. */
        l_print_scene(h,ps.hdc,g->scene);
        l_paint(h,ps.hdc,g);
        EndPaint(h,&ps);return 0;
    }
    if(m==WM_NCDESTROY){
        RemoveWindowSubclass(h,l_drawing,id);
        if(g->target)ID2D1HwndRenderTarget_Release(g->target);
        if(g->factory)ID2D1Factory_Release(g->factory);
        HeapFree(GetProcessHeap(),0,g);
    }
    return DefSubclassProc(h,m,w,l);
}
static void l_canvas(HWND h,int id,const l_shape *shapes){
    l_graphics *g=HeapAlloc(GetProcessHeap(),HEAP_ZERO_MEMORY,sizeof(l_graphics));
    if(!g)L_TRAP("R_GPU");
    g->scene=shapes;
    if(!SetWindowSubclass(GetDlgItem(h,id),l_drawing,1,(DWORD_PTR)g))L_TRAP("R_GPU");
}
