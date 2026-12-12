#include <stdio.h>
#include <string.h>
#include "libtcc.h"

int main(int argc, char **argv)
{
    if (argc == 2 && !strcmp(argv[1], "-v")) {
        puts("TinyCC " POTOM_TCC_VERSION " (x86-64 ELF)");
        return 0;
    }
    if (argc != 5 || strcmp(argv[1], "-c") || strcmp(argv[3], "-o")) {
        fputs("Usage: tcc -c FILE.c -o FILE.o\n", stderr);
        return 2;
    }
    TCCState *compiler = tcc_new();
    if (!compiler) return 1;
    tcc_set_options(compiler, "-nostdinc -nostdlib");
    int status = tcc_set_output_type(compiler, TCC_OUTPUT_OBJ)
        || tcc_add_file(compiler, argv[2])
        || tcc_output_file(compiler, argv[4]);
    tcc_delete(compiler);
    return status;
}
