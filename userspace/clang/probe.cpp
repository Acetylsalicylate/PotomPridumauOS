// Exercise the upstream driver option parser and source buffer in ring 3.
// Stop before preprocessing. Never report a successful compilation.
#include "clang/Basic/LangStandard.h"
#include "clang/Basic/Version.h"
#include "clang/Driver/Options.h"
#include "clang/Driver/Types.h"
#include "llvm/Option/ArgList.h"
#include "llvm/Support/MemoryBuffer.h"
#include <cstdio>

using namespace clang::driver;
using namespace clang::driver::options;

int main(int argc, char **argv) {
    unsigned index = 0, missing = 0;
    auto args = getDriverOptTable().ParseArgs(
        {argv + 1, static_cast<size_t>(argc - 1)}, index, missing);
    if (missing || args.hasArg(OPT_UNKNOWN)) {
        puts("clang-probe: invalid option or missing argument");
        return 1;
    }
    const char *filename = nullptr;
    for (auto arg : args) {
        unsigned id = arg->getOption().getID();
        if (id == OPT_std_EQ) continue;
        if (id != OPT_INPUT || filename) {
            puts("usage: clang-probe [-std=...] file.c|file.cpp");
            return 1;
        }
        filename = arg->getValue();
    }
    if (!filename) return 1;
    auto type = types::lookupTypeForExtension(llvm::StringRef(filename).rsplit('.').second);
    if (type != types::TY_C && type != types::TY_CXX) {
        puts("clang-probe: expected C or C++ source");
        return 1;
    }
    bool cxx = types::isCXX(type);
    auto standard = clang::LangStandard::getLangStandardForName(
        args.getLastArgValue(OPT_std_EQ, cxx ? "gnu++17" : "gnu17"));
    if (!standard || standard->getLanguage() != (cxx ? clang::Language::CXX : clang::Language::C)) {
        puts("clang-probe: invalid language standard");
        return 1;
    }
    auto file = fopen(filename, "rb");
    if (!file) {
        puts("clang-probe: cannot open source");
        return 1;
    }
    long size = fseek(file, 0, SEEK_END) ? -1 : ftell(file);
    if (size < 0 || fseek(file, 0, SEEK_SET)) {
        fclose(file);
        return 1;
    }
    auto source = llvm::WritableMemoryBuffer::getNewUninitMemBuffer(size, filename);
    bool ok = source && fread(source->getBufferStart(), 1, size, file) == static_cast<size_t>(size);
    fclose(file);
    if (!ok) return 1;
    printf("Clang " CLANG_VERSION_STRING " driver: %s %s, %zu bytes\n",
           types::getTypeName(type), standard->getName(), source->getBufferSize());
    return 0;
}
