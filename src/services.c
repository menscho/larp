/* Optional Windows operations, selected by reachability. */
#ifdef L_FILES
static int l_path(const uint8_t *p,uint64_t n,WCHAR *out) {
    if(!n||n>4096)return 0;
    for(uint64_t i=0;i<n;++i)if(!p[i])return 0;
    int count=MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,(const char*)p,(int)n,out,1024);
    out[count]=0;
    return count;
}
static uint64_t l_file_read(const uint8_t *p,uint64_t n,uint8_t *dst,uint64_t cap){
    WCHAR path[1025];if(!l_path(p,n,path))return UINT64_MAX;
    HANDLE h=CreateFileW(path,GENERIC_READ,FILE_SHARE_READ,0,OPEN_EXISTING,FILE_ATTRIBUTE_NORMAL,0);
    if(h==INVALID_HANDLE_VALUE)return UINT64_MAX;
    uint64_t used=0;uint8_t extra;
    for(;;){
        DWORD got;
        if(!ReadFile(h,used==cap?&extra:dst+used,used==cap?1:(DWORD)(cap-used),&got,0)||used+got>cap){used=UINT64_MAX;break;}
        if(!got)break;
        used+=got;
    }
    CloseHandle(h);return used;
}
static _Bool l_file_write(const uint8_t *p,uint64_t n,const uint8_t *data,uint64_t len){
    WCHAR path[1025];if(!l_path(p,n,path))return 0;
    HANDLE h=CreateFileW(path,GENERIC_WRITE,0,0,CREATE_ALWAYS,FILE_ATTRIBUTE_NORMAL,0);
    if(h==INVALID_HANDLE_VALUE)return 0;
    while(len){
        DWORD sent;
        if(!WriteFile(h,data,(DWORD)len,&sent,0)||!sent)break;
        len-=sent;data+=sent;
    }
    return CloseHandle(h)&&!len;
}
static _Bool l_dir_create(const uint8_t *p,uint64_t n){
    WCHAR path[1025];if(!l_path(p,n,path))return 0;
    return CreateDirectoryW(path,0)!=0;
}
static uint64_t l_dir_list(const uint8_t *p,uint64_t n,uint8_t *dst,uint64_t cap){
    WCHAR path[1027];int len=l_path(p,n,path);if(!len)return UINT64_MAX;
    path[len++]='\\';path[len++]='*';path[len]=0;
    WIN32_FIND_DATAW entry;
    HANDLE h=FindFirstFileW(path,&entry);
    if(h==INVALID_HANDLE_VALUE)return GetLastError()==ERROR_FILE_NOT_FOUND?0:UINT64_MAX;
    uint64_t used=0;
    do{
        WCHAR *f=entry.cFileName;
        if(f[0]=='.'&&(!f[1]||(f[1]=='.'&&!f[2])))continue;
        if(used==cap){used=UINT64_MAX;break;}
        int count=WideCharToMultiByte(CP_UTF8,WC_ERR_INVALID_CHARS,f,-1,(char*)dst+used,(int)(cap-used),0,0);
        if(!count){used=UINT64_MAX;break;}
        used+=count;dst[used-1]='\n';
    }while(FindNextFileW(h,&entry));
    if(GetLastError()!=ERROR_NO_MORE_FILES)used=UINT64_MAX;
    FindClose(h);return used;
}
#endif

#ifdef L_NET
#include <winhttp.h>
static uint64_t l_get_url(const WCHAR *host,unsigned port,const WCHAR *path,int tls,uint8_t *out,uint64_t cap){
    HINTERNET session=WinHttpOpen(L"Larp/0.5",WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,0,0,0);
    if(!session)return UINT64_MAX;
    WinHttpSetTimeouts(session,10000,10000,10000,15000);
    HINTERNET conn=WinHttpConnect(session,host,(INTERNET_PORT)port,0);
    HINTERNET req=conn?WinHttpOpenRequest(conn,L"GET",path,0,0,0,tls?WINHTTP_FLAG_SECURE:0):0;
    uint64_t total=UINT64_MAX;
    DWORD status,size=sizeof(status),flags=WINHTTP_DISABLE_REDIRECTS|WINHTTP_DISABLE_COOKIES;
    if(req && WinHttpSetOption(req,WINHTTP_OPTION_DISABLE_FEATURE,&flags,sizeof(flags)) &&
       WinHttpSendRequest(req,0,0,0,0,0,0)&&WinHttpReceiveResponse(req,0)&&
       WinHttpQueryHeaders(req,WINHTTP_QUERY_STATUS_CODE|WINHTTP_QUERY_FLAG_NUMBER,0,&status,&size,0)
       && status>=200 && status<300){
        total=0;uint8_t extra;
        for(;;){
            DWORD count;
            if(!WinHttpReadData(req,total==cap?&extra:out+total,total==cap?1:(DWORD)(cap-total),&count)
                ||total+count>cap){total=UINT64_MAX;break;}
            if(!count)break;
            total+=count;
        }
    }
    if(req)WinHttpCloseHandle(req);
    if(conn)WinHttpCloseHandle(conn);
    WinHttpCloseHandle(session);return total;
}
#endif

#ifdef L_PACK
#include <compressapi.h>
static uint64_t l_pack(int unpack,const uint8_t *src,uint64_t n,uint8_t *dst,uint64_t cap){
    SIZE_T size=0;BOOL ok;
    if(unpack){
        DECOMPRESSOR_HANDLE h;
        if(!CreateDecompressor(COMPRESS_ALGORITHM_XPRESS,0,&h))return UINT64_MAX;
        ok=Decompress(h,(void*)src,n,dst,cap,&size);
        CloseDecompressor(h);
    }else{
        COMPRESSOR_HANDLE h;
        if(!CreateCompressor(COMPRESS_ALGORITHM_XPRESS,0,&h))return UINT64_MAX;
        ok=Compress(h,(void*)src,n,dst,cap,&size);
        CloseCompressor(h);
    }
    return ok?size:UINT64_MAX;
}
#endif

#ifdef L_VAULT
#include <wincred.h>
static _Bool l_key_save(WCHAR *id,const uint8_t *p,uint64_t n){
    if(n==0||n>512)return 0;
    CREDENTIALW item={0};item.Type=CRED_TYPE_GENERIC;item.TargetName=id;
    item.CredentialBlob=(BYTE*)p;item.CredentialBlobSize=(DWORD)n;
    item.Persist=CRED_PERSIST_LOCAL_MACHINE;
    return CredWriteW(&item,0)!=0;
}
static _Bool l_key_load(WCHAR *id,uint8_t *p,uint64_t n){
    PCREDENTIALW item;
    l_wipe(p,n);
    if(!CredReadW(id,CRED_TYPE_GENERIC,0,&item))return 0;
    _Bool ok=item->CredentialBlobSize==n;
    if(ok)for(uint64_t i=0;i<n;++i)p[i]=item->CredentialBlob[i];
    l_wipe(item->CredentialBlob,item->CredentialBlobSize);
    CredFree(item);
    return ok;
}
#endif

#ifdef L_SQL
/* Only load the OS copy. SQL text is static, data is bound separately. */
static int64_t l_sql(const char *file,const char *sql,int bind,int64_t arg) {
    HMODULE h=LoadLibraryExW(L"winsqlite3.dll",0,LOAD_LIBRARY_SEARCH_SYSTEM32);
    if(!h)L_TRAP("R_SQLITE");
#define SQL(ret,name,params) ret (__cdecl *name)params=(void*)GetProcAddress(h,"sqlite3_" #name); if(!name)L_TRAP("R_SQLITE")
    SQL(int,open,(const char *,void **));
    SQL(int,close,(void *));
    SQL(int,prepare_v2,(void *,const char *,int,void **,const char **));
    SQL(int,step,(void *));
    SQL(int,finalize,(void *));
    SQL(int,bind_int64,(void *,int,int64_t));
    SQL(int,bind_parameter_count,(void *));
    SQL(int,column_type,(void *,int));
    SQL(int64_t,column_int64,(void *,int));
    SQL(int,changes,(void *));
#undef SQL
    void *db=0,*stmt=0;
    const char *tail=0;int64_t result=0;
    int ok=!open(file,&db)&&!prepare_v2(db,sql,-1,&stmt,&tail)&&stmt;
    if(ok){
        while(*tail==' '||*tail=='\t'||*tail=='\r'||*tail=='\n')++tail;
        ok=!*tail&&bind_parameter_count(stmt)==bind&&(!bind||!bind_int64(stmt,1,arg));
    }
    if(ok){
        int rc=step(stmt);
        if(rc==100&&column_type(stmt,0)==1)result=column_int64(stmt,0);
        else if(rc==101)result=changes(db);
        else ok=0;
    }
    if(stmt&&finalize(stmt))ok=0;
    if(db&&close(db))ok=0;
    FreeLibrary(h);
    if(!ok)L_TRAP("R_SQLITE");
    return result;
}
#endif

#ifdef L_THREADS
typedef uint64_t (*l_task_fn)(uint64_t);
typedef struct {l_task_fn fn; uint64_t lo,hi,result;} l_range_job;
static DWORD WINAPI l_reduce(void *data){
    l_range_job *job=data;uint64_t sum=0;
    for(uint64_t i=job->lo;i<job->hi;++i)sum+=job->fn(i);
    job->result=sum;
    return 0;
}
static uint64_t l_parallel(l_task_fn fn,uint64_t lo,uint64_t hi,unsigned workers){
    if(hi<=lo)return 0;
    if(hi-lo<workers)workers=(unsigned)(hi-lo);
    l_range_job jobs[16];
    HANDLE threads[16];
    for(unsigned i=0;i<workers;i++){
        uint64_t next=lo+(hi-lo)/(workers-i);
        jobs[i]=(l_range_job){fn,lo,next,0};
        threads[i]=i+1<workers?CreateThread(0,0,l_reduce,jobs+i,0,0):0;
        if(!threads[i])l_reduce(jobs+i);
        lo=next;
    }
    uint64_t total=0;
    for(unsigned i=0;i<workers;i++){
        if(threads[i]){
            if(WaitForSingleObject(threads[i],INFINITE)!=WAIT_OBJECT_0)L_TRAP("R_TASK");
            CloseHandle(threads[i]);
        }
        total+=jobs[i].result;
    }
    return total;
}
#endif
