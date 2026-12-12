#include <stdint.h>
#include <alloca.h>

#define MICROPY_CONFIG_ROM_LEVEL MICROPY_CONFIG_ROM_LEVEL_MINIMUM
#define MICROPY_ENABLE_COMPILER (1)
#define MICROPY_ENABLE_GC (1)
#define MICROPY_HELPER_REPL (1)
#define MICROPY_ENABLE_EXTERNAL_IMPORT (1)
#define MICROPY_PY_BUILTINS_RANGE_ATTRS (1)
#define MICROPY_ALLOC_PATH_MAX (512)
#define MICROPY_HW_BOARD_NAME "PotomPridumauOS"
#define MICROPY_HW_MCU_NAME "x86_64"
#define MP_STATE_PORT MP_STATE_VM
typedef long mp_off_t;

#include <stddef.h>
int mp_hal_stdin_rx_chr(void);
void mp_hal_stdout_tx_str(const char *str);
size_t mp_hal_stdout_tx_strn(const char *str, size_t length);
void mp_hal_set_interrupt_char(int ch);
