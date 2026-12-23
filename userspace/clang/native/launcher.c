/* FAT has no symlinks. Leave the LLVM code in a single installed file and
   forward complete, nul-terminated arguments without invoking the shell. */
#include "platform.h"
#include <stdio.h>
#include <string.h>
#include <strings.h>

int main(int argc, char **argv)
{
    static const char clang[] = "/data/bin/clang";
    const char *name = strrchr(argv[0], '/');
    name = name ? name + 1 : argv[0];
    const char *mode;
    if (!strcasecmp(name, "clang++")) mode = "--driver-mode=g++";
    else if (!strcasecmp(name, "ld.lld")) mode = "--potom-ld";
    else if (!strcasecmp(name, "llvm-ar")) mode = "--potom-llvm-ar";
    else if (!strcasecmp(name, "llvm-ranlib")) mode = "--potom-llvm-ranlib";
    else {
        fprintf(stderr, "%s: unknown tool name\n", name);
        return 1;
    }
    char args[4096];
    size_t used = 0;
    for (int i = 0; i < argc; ++i) {
        const char *arg = i ? argv[i] : mode;
        size_t length = strlen(arg) + 1;
        if (length > sizeof args - used) {
            fprintf(stderr, "%s: argument list too long\n", name);
            return 1;
        }
        memcpy(args + used, arg, length);
        used += length;
    }
    int64_t status = potom_run(clang, sizeof clang - 1, args, used);
    if (status < 0 || status > UINT32_MAX) {
        fprintf(stderr, "%s: cannot run %s (%ld)\n", name, clang, status);
        return 1;
    }
    return (int)status;
}
