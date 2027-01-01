#include <stdio.h>
#include <stdlib.h>
static int cmp(const void*a,const void*b){ long d=*(const long*)a-*(const long*)b; return (d>0)-(d<0); }
int main(){
    long *v = malloc(1000000*sizeof(long));
    long x = 12345;
    for(int i=0;i<1000000;i++){ x=(x*1103515245L+12345)%2147483648L; v[i]=x%1000000; }
    qsort(v,1000000,sizeof(long),cmp);
    printf("%ld %ld %ld\n", v[0], v[500000], v[999999]);
    return 0;
}
