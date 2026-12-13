#include <stdio.h>
#include <stdlib.h>
#include <string.h>

extern int main(int argc, char **argv);

void _start(int argc, char **argv)
{
    size_t table_size = ((size_t)argc + 1) * sizeof(char *);
    size_t bytes = table_size;
    for (int i = 0; i < argc; ++i) bytes += strlen(argv[i]) + 1;
    char **arguments = malloc(bytes);
    if (!arguments) {
        fprintf(stderr, "Cannot allocate program arguments\n");
        exit(1);
    }
    char *next = (char *)arguments + table_size;
    for (int i = 0; i < argc; ++i) {
        size_t length = strlen(argv[i]) + 1;
        arguments[i] = next;
        memcpy(next, argv[i], length);
        next += length;
    }
    arguments[argc] = NULL;
#ifdef POTOM_CXX
    extern void (*__init_array_start[])(void), (*__init_array_end[])(void);
    for (void (**p)(void) = __init_array_start; p != __init_array_end; ++p) (*p)();
#endif
    exit(main(argc, arguments));
}
