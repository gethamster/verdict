#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
/* alloc MB [SECS]: touch MB MiB of memory, hold it SECS seconds, exit 0. */
int main(int argc, char **argv) {
    long mb = argc > 1 ? atol(argv[1]) : 100;
    int secs = argc > 2 ? atoi(argv[2]) : 3;
    size_t n = (size_t)mb << 20;
    char *p = malloc(n);
    if (!p) { perror("malloc"); return 2; }
    for (size_t i = 0; i < n; i += 4096) p[i] = 1;
    printf("allocated %ld MB\n", mb); fflush(stdout);
    sleep(secs);
    printf("alloc done\n"); fflush(stdout);
    return 0;
}
