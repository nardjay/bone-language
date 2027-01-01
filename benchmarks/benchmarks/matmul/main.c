#include <stdio.h>
#include <stdlib.h>
int main(){
    int n=256;
    long *a=malloc(n*n*sizeof(long)),*b=malloc(n*n*sizeof(long)),*c=calloc(n*n,sizeof(long));
    for(int i=0;i<n*n;i++){ a[i]=i%7; b[i]=i%5; }
    for(int i=0;i<n;i++) for(int k=0;k<n;k++){ long aik=a[i*n+k]; for(int j=0;j<n;j++) c[i*n+j]+=aik*b[k*n+j]; }
    printf("%ld\n", c[0]+c[n*n-1]); return 0;
}
