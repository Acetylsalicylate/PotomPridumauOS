#include "llvm/Support/Process.h"
#include "llvm/Support/Signals.h"

namespace llvm::sys {
// COM1 and the desktop terminal use plain text for compiler diagnostics.
bool Process::ColorNeedsFlush() { return false; }
const char *Process::OutputColor(char, bool, bool) { return ""; }
const char *Process::OutputBold(bool) { return ""; }
const char *Process::OutputReverse() { return ""; }
const char *Process::ResetColor() { return ""; }

// Fatal-error cleanup has no registered files yet. Add the removal registry
// alongside RemoveFileOnSignal before enabling object file output.
void RunInterruptHandlers() {}
} // namespace llvm::sys
