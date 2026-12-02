/* Independently linked trusted static ELF. Transport is external fw_cfg -> BootFS. */
static long sc(long n,long a,long b,long c,long d,long e,long f) {
    register long r10 __asm__("r10")=d,r8 __asm__("r8")=e,r9 __asm__("r9")=f; long out;
    __asm__ volatile("syscall":"=a"(out):"a"(n),"D"(a),"S"(b),"d"(c),"r"(r10),"r"(r8),"r"(r9):"rcx","r11","memory"); return out;
}
#ifdef NATIVE
#define PID 13
#define PPID 14
#define SEEK 6
#define DUP 7
#define DUP2 8
#define WAIT 43
#define SPAWN 41
#define EXEC 42
#define PIPE 44
#define SLEEP 20
#define TLS 45
#define CHDIR 33
#define CWD 34
#define MMAP 9
#define MUNMAP 10
#define FSYNC 46
#define FDSYNC 46
#else
#define PID 39
#define PPID 110
#define SEEK 8
#define DUP 32
#define DUP2 33
#define WAIT 61
#define SPAWN 0x56455901
#define EXEC 59
#define PIPE 22
#define SLEEP 35
#define TLS 158
#define CHDIR 80
#define CWD 79
#define MMAP 9
#define MUNMAP 11
#define FSYNC 74
#define FDSYNC 75
#endif
#define EXPECT(expr,val,code) do { if((expr)!=(val)) return code; } while(0)
static const char path[]="/boot/compat-test";
static int equal(const char *a,const char *b) { while(*a && *a==*b){a++;b++;}return *a==*b; }
static int child(char **env) {
    if(!env[0] || !equal(env[0],"TOKEN=child") || env[1]) return 10;
    if(sc(PPID,0,0,0,0,0,0)<=1) return 11;
    char cwd[32]; EXPECT(sc(CWD,(long)cwd,32,0,0,0,0),(long)cwd,84); if(!equal(cwd,"/boot")) return 85;
    EXPECT(sc(3,3,0,0,0,0,0),0,12);
    EXPECT(sc(DUP,5,0,0,0,0,0),3,13);
    EXPECT(sc(3,5,0,0,0,0,0),0,14);
    char magic[3]; EXPECT(sc(0,3,(long)magic,3,0,0,0),3,15);
    if(magic[0]!='E'||magic[1]!='L'||magic[2]!='F') return 16;
    EXPECT(sc(3,3,0,0,0,0,0),0,17);
    long req[2]={0,2000000}; EXPECT(sc(SLEEP,(long)req,0,0,0,0,0),0,18);
    unsigned char data[512]; for(int i=0;i<512;i++) data[i]=(unsigned char)i;
    for(int i=0;i<3;i++) EXPECT(sc(1,4,(long)data,512,0,0,0),512,19);
    return 37;
}
int main(long argc,char **argv,char **env) {
    if(argc==2 && equal(argv[1],"child")) return child(env);
    if(argc==2 && equal(argv[1],"fault")) { __asm__ volatile("ud2"); return 99; }
    if(argc==2 && equal(argv[1],"exec")) {
        if(!env[0] || !equal(env[0],"TOKEN=exec") || !env[1] || env[2]) return 20;
        long expected=0; for(int i=0;env[1][i];i++) expected=expected*10+env[1][i]-'0';
        EXPECT(sc(PID,0,0,0,0,0,0),expected,70);
        char cwd[32]; EXPECT(sc(CWD,(long)cwd,32,0,0,0,0),(long)cwd,88); if(!equal(cwd,"/boot")) return 89;
        long fs=99; EXPECT(sc(TLS,0x1003,(long)&fs,0,0,0,0),0,21); if(fs) return 22;
        unsigned char state[512] __attribute__((aligned(16))); __asm__ volatile("fxsave64 %0":"=m"(state));
        if(state[0]!=0x7f || state[1]!=3 || state[4]!=0 || state[24]!=0x80 || state[25]!=0x1f) return 23;
        for(int i=160;i<416;i++) if(state[i]) return 24;
        EXPECT(sc(3,9,0,0,0,0,0),0,25); // descriptor intentionally survives exec
        static const char done[]="[TEST:M15] exec PID/argv/env/FD/CPU reset PASS\n";
        EXPECT(sc(1,1,(long)done,sizeof(done)-1,0,0,0),sizeof(done)-1,26); return 0;
    }
    if(argc!=1 || !equal(argv[0],path)) return 27;
    EXPECT(sc(99999,0,0,0,0,0,0),-38,28);
    EXPECT(sc(0,99,(long)argv,1,0,0,0),-9,29);
    EXPECT(sc(3,-1,0,0,0,0,0),-9,30);
    EXPECT(sc(DUP,99,0,0,0,0,0),-9,31);
    EXPECT(sc(EXEC,0x10000,0,0,0,0,0),-14,32);
    EXPECT(sc(SPAWN,(long)path,0x10000,0,0,0,0),-14,33);
    EXPECT(sc(PIPE,0x10000,0,0,0,0,0),-14,34);
    EXPECT(sc(0,0,0,0,0,0,0),0,71); EXPECT(sc(1,1,0,0,0,0,0),0,72);
    EXPECT(sc(0,99,0,0,0,0,0),-9,73);
    EXPECT(sc(EXEC,(long)path,0x10000,0,0,0,0),-14,74);
    EXPECT(sc(CHDIR,(long)path,0,0,0,0,0),-20,86);
    static const char boot[]="/boot";
    EXPECT(sc(CHDIR,(long)boot,0,0,0,0,0),0,87);
    char *longargs[18]; for(int i=0;i<17;i++)longargs[i]=(char*)path; longargs[17]=0;
    EXPECT(sc(SPAWN,(long)path,(long)longargs,0,0,0,0),-22,75);
    static const char nullpath[]="/dev/null"; char byte=0;
    EXPECT(sc(2,(long)nullpath,0,0,0,0,0),3,78);
    EXPECT(sc(1,3,(long)&byte,1,0,0,0),-9,79); EXPECT(sc(3,3,0,0,0,0,0),0,80);
    EXPECT(sc(2,(long)nullpath,1,0,0,0,0),3,81);
    EXPECT(sc(0,3,(long)&byte,1,0,0,0),-9,82); EXPECT(sc(3,3,0,0,0,0,0),0,83);
    // Optional M16 persistent-storage fixture. Ordinary unformatted disks skip it.
    static const char m16path[]="/usrs/guest/m16/syscall-fsync.bin";
    long syncfd=sc(2,(long)m16path,1|0x40|0x200,0644,0,0,0);
    if(syncfd>=0) {
        static const char syncdata[]="userspace-fsync-persisted\n";
        EXPECT(sc(1,syncfd,(long)syncdata,sizeof(syncdata)-1,0,0,0),sizeof(syncdata)-1,101);
        EXPECT(sc(FSYNC,syncfd,0,0,0,0,0),0,102);
        EXPECT(sc(3,syncfd,0,0,0,0,0),0,103);
        static const char syncpass[]="[TEST:M16] userspace fsync PASS\n";
        EXPECT(sc(1,1,(long)syncpass,sizeof(syncpass)-1,0,0,0),sizeof(syncpass)-1,104);
        static const char data_path[]="/usrs/guest/m16/syscall-fdatasync.bin";
        long datafd=sc(2,(long)data_path,1|0x40|0x200,0644,0,0,0);
        EXPECT(datafd>=0,1,105);
        static const char data[]="userspace-fdatasync-persisted\n";
        EXPECT(sc(1,datafd,(long)data,sizeof(data)-1,0,0,0),sizeof(data)-1,106);
        EXPECT(sc(FDSYNC,datafd,0,0,0,0,0),0,107);
        EXPECT(sc(3,datafd,0,0,0,0,0),0,108);
        static const char datapass[]="[TEST:M17] userspace fdatasync PASS\n";
        EXPECT(sc(1,1,(long)datapass,sizeof(datapass)-1,0,0,0),sizeof(datapass)-1,109);
    }
    // Exercise both pipe-FD allocation rollback branches and slot reuse.
    for(int filled=28;filled<=29;filled++) {
        long held[29]; for(int i=0;i<filled;i++) { held[i]=sc(2,(long)nullpath,0,0,0,0,0); if(held[i]!=i+3) return 90; }
        int pair[2]; EXPECT(sc(PIPE,(long)pair,0,0,0,0,0),-24,91);
        for(int i=0;i<filled;i++) EXPECT(sc(3,held[i],0,0,0,0,0),0,92);
    }
    int many[8][2]; for(int i=0;i<8;i++) EXPECT(sc(PIPE,(long)many[i],0,0,0,0,0),0,93);
    int extra[2]; EXPECT(sc(PIPE,(long)extra,0,0,0,0,0),-24,94);
    for(int i=0;i<8;i++) for(int j=0;j<2;j++) EXPECT(sc(3,many[i][j],0,0,0,0,0),0,95);
    int status;
    for(int round=0;round<8;round++) {
        int fds[2]; EXPECT(sc(PIPE,(long)fds,0,0,0,0,0),0,35);
        if(fds[0]!=3 || fds[1]!=4) return 36;
        EXPECT(sc(2,(long)path,0,0,0,0,0),5,38);
        unsigned char stat[160]; for(int i=0;i<160;i++) stat[i]=0xaa;
        EXPECT(sc(5,5,(long)stat,0,0,0,0),0,76);
#ifdef NATIVE
        if(stat[88]!=0xaa || stat[16]!=0x6d || stat[17]!=0x81) return 77;
#else
        if(stat[144]!=0xaa || stat[24]!=0x6d || stat[25]!=0x81) return 77;
#endif
        char first; EXPECT(sc(0,5,(long)&first,1,0,0,0),1,39); if(first!=0x7f) return 40;
        char *args[]={(char*)path,"child",0}; char *envs[]={"TOKEN=child",0};
        long pid=sc(SPAWN,(long)path,(long)args,(long)envs,0,0,0); if(pid<=1) return 41;
        EXPECT(sc(WAIT,pid,0,1,0,0,0),0,42); // child cannot complete: pipe capacity is one chunk
        EXPECT(sc(WAIT,pid,0x10000,0,0,0,0),-14,43);
        EXPECT(sc(3,4,0,0,0,0,0),0,44);
        EXPECT(sc(0,3,0x10000,16,0,0,0),-14,96);
        long boundary=sc(MMAP,0,8192,3,0x22,-1,0); if(boundary<0) return 97;
        EXPECT(sc(MUNMAP,boundary+4096,4096,0,0,0,0),0,98);
        EXPECT(sc(0,3,boundary+4096-8,16,0,0,0),-14,99);
        EXPECT(sc(MUNMAP,boundary,4096,0,0,0,0),0,100);
        unsigned char data[512]; int total=0;
        for(;;) { long n=sc(0,3,(long)data,512,0,0,0); if(n<0) return 45; if(!n) break;
            for(int i=0;i<n;i++) { if(data[i]!=(unsigned char)(total+i)) return 46; }
            total+=n; }
        if(total!=1536) return 47;
        EXPECT(sc(WAIT,pid,(long)&status,0,0,0,0),pid,48); if(status!=(37<<8)) return 49;
        EXPECT(sc(WAIT,pid,0,0,0,0,0),-10,50);
        EXPECT(sc(SEEK,5,0,1,0,0,0),4,51); EXPECT(sc(SEEK,5,-1,0,0,0,0),-22,52);
        EXPECT(sc(SEEK,5,(-9223372036854775807L-1),1,0,0,0),-22,53);
        EXPECT(sc(3,5,0,0,0,0,0),0,54); EXPECT(sc(3,3,0,0,0,0,0),0,55);
    }
    int fds[2]; EXPECT(sc(PIPE,(long)fds,0,0,0,0,0),0,56); EXPECT(sc(3,fds[0],0,0,0,0,0),0,57);
    EXPECT(sc(1,fds[1],(long)path,1,0,0,0),-32,58); EXPECT(sc(3,fds[1],0,0,0,0,0),0,59);
    // Expected user fault: wait status collection and execution must still recover.
    char *faultargs[]={(char*)path,"fault",0};
    long fault=sc(SPAWN,(long)path,(long)faultargs,0,0,0,0); if(fault<=1) return 60;
    EXPECT(sc(WAIT,-1,(long)&status,0,0,0,0),fault,61); if(status != 4) return 62;
    EXPECT(sc(2,(long)path,0,0,0,0,0),3,63); EXPECT(sc(DUP2,3,9,0,0,0,0),9,64); EXPECT(sc(3,3,0,0,0,0,0),0,65);
    static const char done[]="[TEST:M15] spawn/wait/FD inheritance/pipe/fault PASS\n";
    EXPECT(sc(1,1,(long)done,sizeof(done)-1,0,0,0),sizeof(done)-1,66);
    long tls=sc(MMAP,0,4096,3,0x22,-1,0); if(tls<0) return 67;
    EXPECT(sc(TLS,0x1002,tls,0,0,0,0),0,68); __asm__ volatile("fld1");
    char pidbuf[24]; long current=sc(PID,0,0,0,0,0,0); int digits=0;
    do {pidbuf[digits++]=(char)('0'+current%10);current/=10;}while(current);
    for(int i=0;i<digits/2;i++){char c=pidbuf[i];pidbuf[i]=pidbuf[digits-i-1];pidbuf[digits-i-1]=c;} pidbuf[digits]=0;
    char *args[]={(char*)path,"exec",0}; char *envs[]={"TOKEN=exec",pidbuf,0};
    sc(EXEC,(long)path,(long)args,(long)envs,0,0,0); return 69;
}
