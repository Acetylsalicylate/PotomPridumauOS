#include "slimcc.h"
#include "platform.h"
#include <fcntl.h>

extern int64_t potom_run(const char *, size_t, const char *, size_t);

void platform_init_driver(void) {
    dumpmachine_str = "x86_64-potompridumau";
    default_as = "/bin/as";
    default_ld = "/bin/ld";
    opt_fpie = 2;
}

void platform_init_cc1(void) {
    define_macro("__ELF__", "1");
    define_macro("__potompridumau__", "1");
    init_ty_lp64();
}

void platform_stdinc_paths(StringArray *paths) {
    add_include_path(paths, "/include");
}

void platform_search_dirs(StringArray *paths) {}

char *potom_tempfile(void) {
    unsigned long id = potom_nanos();
    for (int i = 0; i < 128; i++) {
        char *path = format("/data/cc%lx.tmp", id + i);
        int fd = open(path, O_CREAT | O_EXCL | O_WRONLY, 0600);
        if (fd >= 0) {
            close(fd);
            return path;
        }
        if (errno != EEXIST) break;
        free(path);
    }
    error("cannot create temporary file on /data: %s", strerror(errno));
}

void potom_subprocess(const char **argv) {
    char args[4096];
    size_t used = 0;
    for (int i = 1; argv[i]; i++) {
        size_t len = strlen(argv[i]) + 1;
        if (len > sizeof args - used) error("argument list too long");
        memcpy(args + used, argv[i], len);
        used += len;
    }
    int64_t status = potom_run(argv[0], strlen(argv[0]), args, used);
    if (status) {
        fprintf(stderr, "%s failed (%ld)\n", argv[0], status);
        cleanup_exit(1);
    }
}

void run_assembler(StringArray *args, const char *input, const char *output) {
    run_assembler_gnustyle(args, input, output);
}

void run_linker(StringArray *paths, StringArray *inputs, const char *output) {
    if (opt_shared || opt_r || opt_static_pie || opt_pie)
        error("only static executables are supported");
    StringArray args = {0};
    strarray_push(&args, default_ld);
    strarray_push(&args, "-o");
    strarray_push(&args, output);
    if (!opt_nostartfiles) strarray_push(&args, "/lib/start.o");
    for (int i = 0; i < inputs->len; i++) strarray_push(&args, inputs->data[i]);
    if (!opt_nodefaultlibs && !opt_nolibc) strarray_push(&args, "/lib/libc.o");
    strarray_push(&args, NULL);
    run_subprocess(args.data);
}
