/* Controlled adversarial requests. No external binaries are executed. */
#define BASE 0x8000000000UL
static long sc(long n,long a,long b,long c,long d,long e,long f) {
    register long r10 __asm__("r10")=d, r8 __asm__("r8")=e, r9 __asm__("r9")=f;
    long out;
    __asm__ volatile("syscall":"=a"(out):"a"(n),"D"(a),"S"(b),"d"(c),"r"(r10),"r"(r8),"r"(r9):"rcx","r11","memory");return out;
}
#define EXPECT(expr,value,code) do {if ((expr)!=(value)) return code;} while(0)
static int runtime_test(void) {
    unsigned char expected[512] __attribute__((aligned(16)));
    unsigned char actual[512] __attribute__((aligned(16)));
    long pid=sc(39,0,0,0,0,0,0), fs=1,gs=1;
    __asm__ volatile("fxsave64 %0":"=m"(actual));
    if(actual[4]!=0 || actual[0]!=0x7f || actual[1]!=3 || actual[24]!=0x80 || actual[25]!=0x1f) return 30;
    for(int i=160;i<416;i++) if(actual[i]) return 31;
    EXPECT(sc(158,0x1003,(long)&fs,0,0,0,0),0,32);
    EXPECT(sc(158,0x1004,(long)&gs,0,0,0,0),0,33);
    if(fs || gs) return 34;
    long p=sc(9,0,4096,3,0x22,-1,0); if(p<(long)BASE) return 35;
    ((long*)p)[0]=pid; ((long*)p)[1]=pid+0x1234;
    EXPECT(sc(158,0x1002,p,0,0,0,0),0,36);
    EXPECT(sc(158,0x1001,p+8,0,0,0,0),0,37);
    if(pid&1) __asm__ volatile("fninit; fld1"); else __asm__ volatile("fninit; fldz");
    __asm__ volatile("fxsave64 %0":"=m"(expected));
    expected[1]=(pid&1)?7:11;
    expected[25]=(pid&1)?0x3f:0x5f;
    for(int i=160;i<416;i++) expected[i]=(unsigned char)(i+pid);
    __asm__ volatile("fxrstor64 %0"::"m"(expected):"memory");
    for(int round=0;round<8;round++) {
        EXPECT(sc(24,0,0,0,0,0,0),0,38);
        long sleep[2]={0,1000000};
        EXPECT(sc(35,(long)sleep,0,0,0,0,0),0,39);
        long start[2],now[2];
        EXPECT(sc(228,1,(long)start,0,0,0,0),0,57);
        do {
            EXPECT(sc(228,1,(long)now,0,0,0,0),0,58);
        } while ((now[0]-start[0])*1000000000L + now[1]-start[1] < 20000000L);
        __asm__ volatile("fxsave64 %0":"=m"(actual));
        if(actual[0]!=expected[0] || actual[1]!=expected[1] || actual[4]!=expected[4]) return 40;
        for(int i=24;i<28;i++) if(actual[i]!=expected[i]) return 41;
        for(int i=32;i<42;i++) if(actual[i]!=expected[i]) return 42;
        for(int i=160;i<416;i++) if(actual[i]!=expected[i]) return 43;
        long fvalue,gvalue;
        __asm__ volatile("mov %%fs:0,%0; mov %%gs:0,%1":"=r"(fvalue),"=r"(gvalue));
        if(fvalue!=pid || gvalue!=pid+0x1234) return 44;
        EXPECT(sc(158,0x1003,(long)&fs,0,0,0,0),0,45);
        EXPECT(sc(158,0x1004,(long)&gs,0,0,0,0),0,46);
        if(fs!=p || gs!=p+8) return 47;
    }
    EXPECT(sc(158,0x1002,0,0,0,0,0),0,48);
    EXPECT(sc(158,0x1001,0,0,0,0,0),0,49);
    EXPECT(sc(11,p,4096,0,0,0,0),0,50);
    // Return ENOSYS for semantics the kernel does not implement.
    const long unsupported[]={57,56,202,218,273,302,41,42,43,44,45,48,49,50,230,96,89,9999};
    for(unsigned i=0;i<sizeof(unsupported)/sizeof(*unsupported);i++)
        EXPECT(sc(unsupported[i],0,0,0,0,0,0),-38,51);
    EXPECT(sc(59,0,0,0,0,0,0),-14,67);
    EXPECT(sc(61,-1,0,1,0,0,0),-10,65);
    EXPECT(sc(61,-1,0,2,0,0,0),-22,66);
    long tm[2]={0,0};
    EXPECT(sc(228,1,(long)tm,0,0,0,0),0,54);
    if(tm[0]<0 || tm[1]<0 || tm[1]>=1000000000) return 55;
    EXPECT(sc(228,2,(long)tm,0,0,0,0),-38,56);
    static const char nullpath[]="/dev/null";
    EXPECT(sc(2,(long)nullpath,0x80000000,0,0,0,0),-22,59);
    EXPECT(sc(257,0,(long)nullpath,0,0,0,0),-9,60);
    long fds[29];
    for(int i=0;i<29;i++) { fds[i]=sc(2,(long)nullpath,0,0,0,0,0); if(fds[i]!=i+3) return 61; }
    EXPECT(sc(2,(long)nullpath,0,0,0,0,0),-24,62);
    for(int i=0;i<29;i++) EXPECT(sc(3,fds[i],0,0,0,0,0),0,63);
    EXPECT(sc(3,-1,0,0,0,0,0),-9,64);
    long badsleep[2]={61,0};
    EXPECT(sc(35,(long)badsleep,0,0,0,0,0),-22,52);
    static const char done[]="[TEST:M14] Ring3 FPU/TLS/syscall/sleep PASS\n";
    EXPECT(sc(1,1,(long)done,sizeof(done)-1,0,0,0),sizeof(done)-1,53);
    return 0;
}
int main(void) {
    EXPECT(sc(1,1,0x10000,8,0,0,0),-14,1);
    EXPECT(sc(1,1,BASE+0x800000,8,0,0,0),-14,2);
    EXPECT(sc(1,1,0x800000000000UL,8,0,0,0),-14,3);
    EXPECT(sc(9,0x400000,4096,3,0x32,-1,0),-14,4);
    EXPECT(sc(10,0x400000,4096,1,0,0,0),-14,5);
    EXPECT(sc(11,0x400000,4096,0,0,0,0),-14,6);
    EXPECT(sc(9,0,-1,3,0x22,-1,0),-14,7);
    EXPECT(sc(158,0x1002,0x800000000000UL,0,0,0,0),-14,8);
    EXPECT(sc(9,0,4096,3,0x40022,-1,0),-22,23);
    long p=sc(9,0,8192,3,0x22,-1,0); if(p<(long)BASE) return 9;
    EXPECT(sc(11,p+4096,4096,0,0,0,0),0,10);
    EXPECT(sc(1,1,p+4096-8,16,0,0,0),-14,11);
    EXPECT(sc(10,p,4096,1,0,0,0),0,12);
    EXPECT(sc(318,p,8,0,0,0,0),-14,13);
    EXPECT(sc(10,p,4096,0,0,0,0),0,14);
    EXPECT(sc(1,1,p,8,0,0,0),-14,15);
    EXPECT(sc(10,p,4096,3,0,0,0),0,16);
    EXPECT(sc(318,p,8,0,0,0,0),8,17);
    EXPECT(sc(10,p,4096,7,0,0,0),-22,18);
    EXPECT(sc(79,p,128,0,0,0,0),p,19);
    if(((char*)p)[0]!='/' || ((char*)p)[1]!=0) return 20;
    EXPECT(sc(11,p,4096,0,0,0,0),0,21);
    static const char done[]="[TEST:M13] Ring3 invalid syscalls PASS\n";
    EXPECT(sc(1,1,(long)done,sizeof(done)-1,0,0,0),sizeof(done)-1,22);
    return runtime_test();
}
