/* All text views are byte-counted, including embedded zeroes. */
static _Bool l_equal(const uint8_t *a,uint64_t m,const uint8_t *b,uint64_t n) {
    if(m!=n)return 0;
    for(uint64_t i=0;i<n;++i)if(a[i]!=b[i])return 0;
    return 1;
}
static uint64_t l_copy(const uint8_t *a,uint64_t n,uint8_t *dst,uint64_t cap) {
    if(n>cap)L_TRAP("R_BOUNDS");
    for(uint64_t i=0;i<n;++i)dst[i]=a[i];
    return n;
}
static uint64_t l_utf8(const uint8_t *s,uint64_t n) {
    uint64_t count=0;
    for(uint64_t i=0;i<n;++count) {
        uint8_t c=s[i++];
        if(c<128)continue;
        if(c<194||c>244)return UINT64_MAX;
        unsigned rest=c<224?1:c<240?2:3;
        if(rest>n-i)return UINT64_MAX;
        if((c==224&&s[i]<160)||(c==237&&s[i]>=160)||
           (c==240&&s[i]<144)||(c==244&&s[i]>=144))return UINT64_MAX;
        while(rest--)if((s[i++]&192)!=128)return UINT64_MAX;
    }
    return count;
}

#ifdef L_JSON
/* Bounded recursive descent, no allocation. Capture a top-level value as
   its original JSON token. Strings compare and decode after unescaping. */
typedef struct {
    const uint8_t *p,*end,*key,*found;
    uint64_t keylen,len;
} l_json;
static void l_space(l_json *j) {
    while(j->p!=j->end && (*j->p==32||*j->p==9||*j->p==10||*j->p==13))++j->p;
}
static _Bool l_take(l_json *j,uint8_t c) {
    if(j->p==j->end||*j->p!=c)return 0;
    ++j->p;return 1;
}
static int l_u4(l_json *j) {
    if(j->end-j->p<4)return -1;
    int x=0;
    for(unsigned i=0;i<4;i++){
        uint8_t c=*j->p++;
        int d=c>='0'&&c<='9'?c-'0':(c|32)>='a'&&(c|32)<='f'?(c|32)-'a'+10:-1;
        if(d<0)return -1;
        x=16*x+d;
    }
    return x;
}
static uint64_t l_string(l_json *j,uint8_t *out,uint64_t cap,_Bool *match) {
    if(!l_take(j,'"'))return UINT64_MAX;
    uint64_t used=0;
    while(j->p!=j->end){
        uint8_t c=*j->p++;
        if(c=='"'){
            if(match&&used!=j->keylen)*match=0;
            return used;
        }
        if(c<32)return UINT64_MAX;
        uint8_t seq[4]; unsigned count=1;seq[0]=c;
        if(c=='\\'){
            if(j->p==j->end)return UINT64_MAX;
            c=*j->p++;
            switch(c){
                case '"':case '\\':case '/':seq[0]=c;break;
                case 'n':seq[0]=10;break; case 'r':seq[0]=13;break; case 't':seq[0]=9;break;
                case 'b':seq[0]=8;break; case 'f':seq[0]=12;break;
                case 'u':{
                    int x=l_u4(j);
                    if(x<0 || (x>=0xdc00&&x<=0xdfff))return UINT64_MAX;
                    if(x>=0xd800&&x<=0xdbff){
                        if(!l_take(j,'\\')||!l_take(j,'u'))return UINT64_MAX;
                        int y=l_u4(j);if(y<0xdc00||y>0xdfff)return UINT64_MAX;
                        x=0x10000+((x-0xd800)<<10)+y-0xdc00;
                    }
                    count=x<128?1:x<2048?2:x<65536?3:4;
                    for(unsigned k=count-1;k;k--){seq[k]=128|(x&63);x>>=6;}
                    seq[0]=(count==1?0:count==2?192:count==3?224:240)|x;
                    break;
                }
                default:return UINT64_MAX;
            }
        }
        for(unsigned i=0;i<count;i++,used++){
            if(match && (used>=j->keylen || seq[i]!=j->key[used]))*match=0;
            if(out){if(used>=cap)return UINT64_MAX;out[used]=seq[i];}
        }
    }
    return UINT64_MAX;
}
static _Bool l_digits_json(l_json *j){
    const uint8_t *start=j->p;
    while(j->p<j->end && *j->p>='0'&&*j->p<='9')++j->p;
    return j->p!=start;
}
static _Bool l_value(l_json *j,unsigned level){
    if(level>64)return 0;
    l_space(j);
    if(j->p==j->end)return 0;
    uint8_t c=*j->p;
    if(c=='"')return l_string(j,0,0,0)!=UINT64_MAX;
    if(c=='{'||c=='['){
        ++j->p;uint8_t close=c=='{'?'}':']';l_space(j);
        if(l_take(j,close))return 1;
        do {
            l_space(j);
            _Bool match=c=='{'&&level==0&&j->key;
            if(c=='{'){
                if(l_string(j,0,0,match?&match:0)==UINT64_MAX)return 0;
                l_space(j);if(!l_take(j,':'))return 0;l_space(j);
            }
            const uint8_t *begin=j->p;
            if(!l_value(j,level+1))return 0;
            if(match){
                if(j->found)return 0;
                j->found=begin;j->len=(uint64_t)(j->p-begin);
            }
            l_space(j);
        }while(l_take(j,','));
        return l_take(j,close);
    }
    if(c=='t'||c=='f'||c=='n'){
        const char *s=c=='t'?"true":c=='f'?"false":"null";
        while(*s)if(!l_take(j,(uint8_t)*s++))return 0;
        return 1;
    }
    l_take(j,'-');
    if(!l_take(j,'0')&&!l_digits_json(j))return 0;
    if(l_take(j,'.')&&!l_digits_json(j))return 0;
    if(l_take(j,'e')||l_take(j,'E')){
        if(!l_take(j,'-'))l_take(j,'+');
        if(!l_digits_json(j))return 0;
    }
    return 1;
}
static uint64_t l_parse_json(const uint8_t *p,uint64_t n,const uint8_t *key,uint64_t size,
                              uint8_t *out,uint64_t cap) {
    l_json j={p,p+n,key,0,size,0};
    if(l_utf8(p,n)==UINT64_MAX||!l_value(&j,0))return UINT64_MAX;
    l_space(&j);
    if(j.p!=j.end)return UINT64_MAX;
    if(!key)return 0;
    if(!j.found||j.len>cap)return UINT64_MAX;
    return l_copy(j.found,j.len,out,cap);
}
static uint64_t l_unquote(const uint8_t *p,uint64_t n,uint8_t *out,uint64_t cap){
    l_json j={p,p+n};
    if(l_utf8(p,n)==UINT64_MAX)return UINT64_MAX;
    l_space(&j);uint64_t used=l_string(&j,out,cap,0);l_space(&j);
    return j.p==j.end?used:UINT64_MAX;
}
static uint64_t l_quote(const uint8_t *p,uint64_t n,uint8_t *out,uint64_t cap){
    if(cap<2||l_utf8(p,n)==UINT64_MAX)return UINT64_MAX;
    uint64_t k=0;
    out[k++]='"';
    for(uint64_t i=0;i<n;++i){
        uint8_t c=p[i];
        if(c<32){
            if(cap-k<7)return UINT64_MAX;
            out[k++]='\\';out[k++]='u';out[k++]='0';out[k++]='0';
            out[k++]='0'+(c>>4);out[k++]="0123456789abcdef"[c&15];
        } else {
            if(c=='"'||c=='\\'){if(cap-k<3)return UINT64_MAX;out[k++]='\\';}
            if(cap-k<2)return UINT64_MAX;
            out[k++]=c;
        }
    }
    out[k++]='"';return k;
}
#endif
