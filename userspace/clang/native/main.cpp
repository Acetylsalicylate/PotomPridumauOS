// The guest has no fork/exec. Keep the Clang driver in charge of planning,
// but dispatch frontend, integrated assembler and linker jobs in-process.
#include "clang/Basic/Diagnostic.h"
#include "clang/Driver/Compilation.h"
#include "clang/Driver/Driver.h"
#include "clang/Driver/Options.h"
#include "clang/Driver/ToolChain.h"
#include "clang/Frontend/CompilerInstance.h"
#include "clang/Frontend/CompilerInvocation.h"
#include "clang/Frontend/TextDiagnosticPrinter.h"
#include "clang/FrontendTool/Utils.h"
#include "clang/Lex/PreprocessorOptions.h"
#include "lld/Common/Driver.h"
#include "llvm/ADT/DenseMap.h"
#include "llvm/Option/ArgList.h"
#include "llvm/Support/Allocator.h"
#include "llvm/Support/CommandLine.h"
#include "llvm/Support/Endian.h"
#include "llvm/Support/FileSystem.h"
#include "llvm/Support/LLVMDriver.h"
#include "llvm/Support/MemoryBuffer.h"
#include "llvm/Support/TargetSelect.h"
#include "llvm/Support/VirtualFileSystem.h"

LLD_HAS_DRIVER(elf)
int cc1as_main(llvm::ArrayRef<const char *>, const char *, void *);
int llvm_ar_main(int, char **, const llvm::ToolContext &);

namespace {
using namespace clang;
using namespace clang::driver;
using llvm::ArrayRef;
using llvm::StringRef;
using Args = llvm::SmallVector<const char *, 64>;
constexpr char target[] = "x86_64-unknown-none-elf";
constexpr char sdk[] = "/data/share/clang";
constexpr uint64_t maxHeaderBytes = 64u << 20;

// The image uses exactly the same record layout as tools/pack-rootfs.py.
// Only accept descendants of the SDK, never paths into the real filesystem.
bool unpack(StringRef data, llvm::vfs::InMemoryFileSystem &fs) {
    if (!data.starts_with("PFS1") || data.size() > maxHeaderBytes) return false;
    llvm::DenseMap<uint32_t, std::string> directories;
    directories[0] = sdk;
    size_t pos = 4;
    while (pos < data.size()) {
        if (data.size() - pos < 12) return false;
        uint32_t at = pos;
        auto field = [&] {
            pos += 4;
            return llvm::support::endian::read32le(data.data() + pos - 4);
        };
        auto parent = directories.find(field());
        uint32_t size = field(), length = field();
        if (parent == directories.end() || !length || length > 255 ||
            length > data.size() - pos) return false;
        auto name = data.substr(pos, length);
        if (name == "." || name == ".." || name.contains('/') || name.contains('\0'))
            return false;
        pos += length;
        std::string path = parent->second + "/" + name.str();
        if (path.size() > 4096) return false;
        if (size == UINT32_MAX) {
            directories[at] = std::move(path);
        } else {
            if (size > data.size() - pos ||
                !fs.addFile(path, 0, llvm::MemoryBuffer::getMemBufferCopy(data.substr(pos, size), path)))
                return false;
            pos += size;
        }
    }
    return fs.exists(std::string(sdk) + "/include/stdio.h");
}

class Headers {
    llvm::IntrusiveRefCntPtr<llvm::vfs::OverlayFileSystem> files;
public:
    bool install(CompilerInstance &compiler) {
        if (!files) {
            const std::string path = std::string(sdk) + "/headers.pfs";
            // File-backed mmap is unavailable. Reject an oversized or
            // truncated archive before asking LLVM to allocate its buffer.
            uint64_t bytes;
            if (auto error = llvm::sys::fs::file_size(path, bytes)) {
                llvm::errs() << "clang: cannot read " << path << ": " << error.message() << '\n';
                return false;
            }
            if (bytes < 4 || bytes > maxHeaderBytes) {
                llvm::errs() << "clang: invalid SDK header archive size\n";
                return false;
            }
            auto image = llvm::MemoryBuffer::getFile(path);
            if (!image) {
                llvm::errs() << "clang: cannot read SDK: " << image.getError().message() << '\n';
                return false;
            }
            auto headers = llvm::makeIntrusiveRefCnt<llvm::vfs::InMemoryFileSystem>();
            if ((*image)->getBufferSize() != bytes || !unpack((*image)->getBuffer(), *headers)) {
                llvm::errs() << "clang: invalid SDK header archive\n";
                return false;
            }
            files = llvm::makeIntrusiveRefCnt<llvm::vfs::OverlayFileSystem>(
                llvm::vfs::getRealFileSystem());
            files->pushOverlay(headers);
        }
        auto vfs = createVFSFromCompilerInvocation(compiler.getInvocation(),
                                                   compiler.getDiagnostics(), files);
        return vfs && compiler.createFileManager(std::move(vfs));
    }
};

bool compile(ArrayRef<const char *> args, DiagnosticsEngine &diags, Headers &headers) {
    CompilerInstance compiler;
    if (!CompilerInvocation::CreateFromArgs(compiler.getInvocation(), args, diags))
        return false;
    // libc++ needs the extended C declarations even in -std=c++23 mode.
    // Let an explicit -U on the command line take precedence.
    if (compiler.getLangOpts().CPlusPlus) {
        auto &macros = compiler.getPreprocessorOpts().Macros;
        macros.emplace(macros.begin(), "_GNU_SOURCE", false);
    }
    // A second translation unit can follow in the same address space.
    compiler.getFrontendOpts().DisableFree = false;
    compiler.getCodeGenOpts().DisableFree = false;
    compiler.createDiagnostics();
    return compiler.hasDiagnostics() && headers.install(compiler) &&
           ExecuteCompilerInvocation(&compiler);
}

bool link(ArrayRef<const char *> args, bool runtime, bool startup, bool dryRun = false) {
    bool relocatable = false, script = false;
    for (StringRef arg : args) {
        if (arg == "-r" || arg == "--relocatable") relocatable = true;
        if (arg.starts_with("-T") || arg == "--script" || arg.starts_with("--script="))
            script = true;
        if (arg == "-shared" || arg == "--shared" || arg == "-pie" || arg == "--pie") {
            llvm::errs() << "ld.lld: the guest loader requires a static executable\n";
            return false;
        }
    }
    Args command{"ld.lld", "-static", "-L", sdk};
    if (!relocatable) {
        command.append({"-z", "max-page-size=4096", "-z", "noexecstack",
                        "--build-id=none", "--gc-sections"});
        if (!script)
            command.append({"-T", "/data/share/clang/linker.ld", "--defsym=__heap_size=1048576"});
        if (startup) command.push_back("/data/share/clang/start.o");
    }
    command.append(args.begin(), args.end());
    if (runtime && !relocatable)
        command.append({"-u", "potom_format_float", "--start-group", "-lc++", "-lc",
                        "-lm", "-lbuiltins", "--end-group"});
    if (dryRun) {
        for (StringRef arg : command)
            llvm::errs() << " \"" << arg << '"';
        llvm::errs() << '\n';
        return true;
    }
    const lld::DriverDef drivers[] = {{lld::Gnu, &lld::elf::link}};
    return lld::lldMain(command, llvm::outs(), llvm::errs(), drivers).retCode == 0;
}
} // namespace

int main(int argc, char **argv) {
    // llvm-ar implements both archive commands. It selects the mode from
    // argv[0] and handles its own response files and target initialization.
    if (argc > 1 && (StringRef(argv[1]) == "--potom-llvm-ar" ||
                     StringRef(argv[1]) == "--potom-llvm-ranlib")) {
        argv[1] += sizeof("--potom-") - 1;
        return llvm_ar_main(argc - 1, argv + 1, {argv[1], nullptr, false});
    }
    llvm::InitializeNativeTarget();
    llvm::InitializeNativeTargetAsmPrinter();
    llvm::InitializeNativeTargetAsmParser();
    // The kernel limits argv to one page. LLVM response files allow longer
    // lists of sources and linker inputs, including quoted paths.
    llvm::BumpPtrAllocator storage;
    llvm::cl::ExpansionContext expand(storage, llvm::cl::TokenizeGNUCommandLine);
    Args user(argv + 1, argv + argc);
    if (auto error = expand.expandResponseFiles(user)) {
        llvm::logAllUnhandledErrors(std::move(error), llvm::errs(), "clang: ");
        return 1;
    }
    if (!user.empty() && StringRef(user.front()) == "--potom-ld")
        return link(ArrayRef<const char *>(user).drop_front(), false, false) ? 0 : 1;
    auto options = llvm::makeIntrusiveRefCnt<DiagnosticOptions>();
    DiagnosticsEngine diags(llvm::makeIntrusiveRefCnt<DiagnosticIDs>(), options,
                            new TextDiagnosticPrinter(llvm::errs(), options.get()));
    Driver driver(argv[0], target, diags);
    driver.setTargetAndMode(ToolChain::getTargetAndModeFromProgramName(argv[0]));
    Args args{argv[0], "--no-default-config", "--start-no-unused-arguments",
              "--sysroot=/data/share/clang",
              "-resource-dir=/data/share/clang/resource", "-D__potompridumau__", "-D__potom__",
              "-D__unix__",
              "-fno-stack-protector", "-mno-red-zone", "-mcmodel=large", "-fno-pie",
              "-fno-exceptions", "-fno-rtti", "-ffunction-sections", "-fdata-sections",
              "-nostdlib", "--end-no-unused-arguments"};
    bool runtime = true, startup = true;
    for (StringRef arg : user) {
        if (arg == "--") break;
        if (arg == "-nostdlib" || arg == "-r") runtime = startup = false;
        if (arg == "-nostartfiles") startup = false;
        if (arg == "-nodefaultlibs") runtime = false;
    }
    args.append(user.begin(), user.end());
    std::unique_ptr<Compilation> compilation(driver.BuildCompilation(args));
    if (!compilation || compilation->containsError() || diags.hasErrorOccurred()) return 1;
    if (compilation->getDefaultToolChain().getTriple().str() != target) {
        llvm::errs() << "clang: only " << target << " is supported\n";
        return 1;
    }
    const auto &parsed = compilation->getArgs();
    if (parsed.hasArg(clang::driver::options::OPT_shared, clang::driver::options::OPT_pie,
                      clang::driver::options::OPT_pthread)) {
        llvm::errs() << "clang: this target supports only static, single-threaded programs\n";
        return 1;
    }
    using namespace clang::driver::options;
    if (parsed.hasFlag(OPT_frtti, OPT_fno_rtti, false) ||
        parsed.hasFlag(OPT_fexceptions, OPT_fno_exceptions, false) ||
        parsed.hasFlag(OPT_fcxx_exceptions, OPT_fno_cxx_exceptions, false)) {
        llvm::errs() << "clang: the guest C++ runtime has no exceptions or RTTI\n";
        return 1;
    }
    bool dryRun = parsed.hasArg(clang::driver::options::OPT__HASH_HASH_HASH);
    Headers headers;
    for (const auto &job : compilation->getJobs()) {
        llvm::cl::ResetAllOptionOccurrences();
        ArrayRef<const char *> params(job.getArguments());
        if (job.getSource().getKind() == Action::LinkJobClass) {
            if (!link(params, runtime, startup, dryRun)) return 1;
        } else if (dryRun) {
            job.Print(llvm::errs(), "\n", true);
        } else if (!params.empty() && StringRef(params.front()) == "-cc1") {
            if (!compile(params.drop_front(), diags, headers)) return 1;
        } else if (!params.empty() && StringRef(params.front()) == "-cc1as") {
            if (cc1as_main(params.drop_front(), argv[0], nullptr)) return 1;
        } else {
            llvm::errs() << "clang: unsupported external tool " << job.getExecutable() << '\n';
            return 1;
        }
    }
    return 0;
}
