#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "py/builtin.h"
#include "py/compile.h"
#include "py/cstack.h"
#include "py/gc.h"
#include "py/runtime.h"
#include "shared/runtime/gchelper.h"
#include "shared/runtime/pyexec.h"
#include "platform.h"
#include "genhdr/mpversion.h"

static _Alignas(16) unsigned char heap[512 * 1024];

static int execute(const char *code, const char *path) {
    nlr_buf_t jump;
    if (nlr_push(&jump) != 0) {
        mp_obj_print_exception(&mp_plat_print, (mp_obj_t)jump.ret_val);
        return 1;
    }
    mp_lexer_t *lexer = path
        ? mp_lexer_new_from_file(qstr_from_str(path))
        : mp_lexer_new_from_str_len(MP_QSTR__lt_stdin_gt_, code, strlen(code), 0);
    qstr name = lexer->source_name;
    mp_parse_tree_t tree = mp_parse(lexer, MP_PARSE_FILE_INPUT);
    mp_call_function_0(mp_compile(&tree, name, false));
    nlr_pop();
    return 0;
}

int main(int argc, char **argv) {
    if (argc == 2 && (!strcmp(argv[1], "-V") || !strcmp(argv[1], "--version"))) {
        puts("MicroPython " MICROPY_GIT_TAG " on PotomPridumauOS");
        return 0;
    }
    if ((argc == 2 && argv[1][0] == '-') || argc > 3 || (argc == 3 && strcmp(argv[1], "-c") != 0)) {
        fputs("Usage: micropython [-V | -c code | file.py]\n", stderr);
        return 2;
    }
    mp_cstack_init_with_sp_here(96 * 1024);
    gc_init(heap, heap + sizeof(heap));
    mp_init();
    int status = argc == 1 ? pyexec_friendly_repl()
        : argc == 2 ? execute(NULL, argv[1]) : execute(argv[2], NULL);
    mp_deinit();
    return status == PYEXEC_FORCED_EXIT ? 0 : status;
}

void gc_collect(void) {
    gc_collect_start();
    gc_helper_collect_regs_and_stack();
    gc_collect_end();
}

mp_lexer_t *mp_lexer_new_from_file(qstr filename) {
    FILE *file = fopen(qstr_str(filename), "r");
    if (!file) mp_raise_OSError(errno);
    if (fseek(file, 0, SEEK_END) != 0) {
        fclose(file);
        mp_raise_OSError(EIO);
    }
    long size = ftell(file);
    if (size < 0 || size > 256 * 1024 || fseek(file, 0, SEEK_SET) != 0) {
        fclose(file);
        mp_raise_OSError(EIO);
    }
    char *code = m_new_maybe(char, size + 1);
    if (!code) {
        fclose(file);
        mp_raise_OSError(ENOMEM);
    }
    size_t length = fread(code, 1, size, file);
    fclose(file);
    if (length != (size_t)size) {
        m_del(char, code, size + 1);
        mp_raise_OSError(EIO);
    }
    code[length] = 0;
    return mp_lexer_new_from_str_len(filename, code, length, size + 1);
}

mp_import_stat_t mp_import_stat(const char *path) {
    (void)path;
    return MP_IMPORT_STAT_NO_EXIST;
}

void nlr_jump_fail(void *exception) {
    (void)exception;
    abort();
}

int mp_hal_stdin_rx_chr(void) {
    unsigned char ch;
    while (1) {
        int64_t result = potom_read(0, &ch, 1);
        if (result > 0) return ch == '\n' ? '\r' : ch;
        if (result != -EAGAIN) return 4;
        potom_pause_ms(5);
    }
}

void mp_hal_set_interrupt_char(int ch) { (void)ch; }

size_t mp_hal_stdout_tx_strn(const char *str, size_t length) {
    return fwrite(str, 1, length, stdout);
}
