include $(MICROPY_SOURCE)/py/mkenv.mk

QSTR_DEFS = qstrdefsport.h
include $(TOP)/py/py.mk

CFLAGS += -I. -I$(TOP) -I$(BUILD) -I$(POTOM_ABI) -DNDEBUG
CFLAGS += -Os -std=gnu11 -fno-pie -fno-stack-protector -ffreestanding
CFLAGS += -ffunction-sections -fdata-sections -mno-red-zone -mcmodel=large

SRC_C = main.c shared/runtime/gchelper_generic.c shared/runtime/pyexec.c \
        shared/readline/readline.c shared/runtime/stdout_helpers.c
SRC_QSTR += $(SRC_C)
OBJ += $(PY_CORE_O) $(addprefix $(BUILD)/,$(SRC_C:.c=.o))

all: $(BUILD)/micropython.a

$(BUILD)/micropython.a: $(OBJ)
	$(AR) rcs $@ $^

include $(TOP)/py/mkrules.mk
