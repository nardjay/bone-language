// C has no std hashmap; simple open-addressing table, string keys hashed FNV-1a.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define CAP 1048576
static char *keys[CAP]; static long vals[CAP];
static unsigned long hash(const char*s){ unsigned long h=1469598103934665603UL; while(*s){ h^=(unsigned char)*s++; h*=1099511628211UL; } return h; }
static void put(char*k,long v){ unsigned long i=hash(k)&(CAP-1); while(keys[i] && strcmp(keys[i],k)) i=(i+1)&(CAP-1); keys[i]=k; vals[i]=v; }
static long get(const char*k){ unsigned long i=hash(k)&(CAP-1); while(keys[i] && strcmp(keys[i],k)) i=(i+1)&(CAP-1); return vals[i]; }
int main(){
    for(long i=0;i<500000;i++){ char *k=malloc(24); sprintf(k,"key%ld",i); put(k,i); }
    long s=0; char buf[24];
    for(long i=0;i<500000;i++){ sprintf(buf,"key%ld",i); s+=get(buf); }
    printf("%ld\n",s); return 0;
}
