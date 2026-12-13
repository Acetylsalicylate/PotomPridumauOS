#pragma once
// Do not propagate Linux CMake feature detection into the guest.
#include "llvm/Config/llvm-config.h"
#define HAVE_ERRNO_H 1
#define HAVE_FCNTL_H 1
#define HAVE_SYS_MMAN_H 1
#define HAVE_SYS_STAT_H 1
#define HAVE_SYS_TYPES_H 1
#define HAVE_UNISTD_H 1
#define HAVE_GETPAGESIZE 1
#define LLVM_SUPPORT_XCODE_SIGNPOSTS 0
