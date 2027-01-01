#include <stdio.h>
#include <stdlib.h>
#include <string.h>
int main(){
    size_t cap = 200000*5;
    char *s = malloc(cap);
    size_t len = 0;
    for(int i=0;i<200000;i++){ if(i) s[len++]='-'; memcpy(s+len,"bone",4); len+=4; }
    printf("%zu\n", len);
    return 0;
}
