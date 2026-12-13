#pragma once

#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>

#ifdef _WIN32
#include <windows.h>
using ProcessId = DWORD;
#else
#include <sys/types.h>
using ProcessId = pid_t;
#endif

// One row of the process table. Restricted per-process data may be unavailable.
struct ProcessInfo {
    ProcessId pid = 0;
    ProcessId ppid = 0;
    std::size_t threads = 0;
    ProcessId session = 0;
    std::optional<std::size_t> handles;
    int priority = 0;
    std::uint64_t creation = 0;  // platform start timestamp, used to detect PID reuse
    std::uint64_t cpu_time = 0;  // BSP timestamp counter ticks
    double cpu_percent = 0.0;    // share of the BSP, 0..100; only meaningful after a second refresh
    bool has_cpu_percent = false;
    std::size_t working_set = 0;
    std::size_t private_bytes = 0;
    std::size_t pagefile_bytes = 0;
    std::string name;
    std::string path;  // full image path
    std::string user;
};
