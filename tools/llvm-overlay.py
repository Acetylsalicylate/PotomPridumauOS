#!/usr/bin/env python3
"""Build a Clang VFS overlay for the target, leaving host TableGen untouched."""
import json
from pathlib import Path


SOURCE = Path("build/llvm-src").resolve()
OUTPUT = Path("build/llvm-native/overlay").resolve()
files = []


def write(path, text):
    if not path.exists() or path.read_text() != text:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)


def adapt(name, changes):
    original = SOURCE / name
    content = original.read_text()
    for before, after in changes:
        if content.count(before) != 1:
            raise SystemExit(f"unsupported LLVM source in {name}: {before!r}")
        content = content.replace(before, after)
    result = OUTPUT / name
    write(result, content)
    files.append({"type": "file", "name": str(original), "external-contents": str(result)})


# argv[0] is supplied by the kernel. Both the boot archive and the mounted
# disks are local. The writable volume is also where we create temporaries.
adapt("llvm/lib/Support/Unix/Path.inc", [
    ("#error GetMainExecutable is not implemented on this host yet.",
     '  return argv0 ? argv0 : "";'),
    ("  return !!(STATVFS_F_FLAG(Vfs) & MNT_LOCAL);", "  return true;"),
    ("static const char *getDefaultTempDir(bool ErasedOnReboot) {",
     'static const char *getDefaultTempDir(bool ErasedOnReboot) {\n  return "/data";'),
])

# There is no signal delivery, child process or shared file description in
# the guest. In particular, SafelyCloseFileDescriptor must still close its
# descriptor when POSIX signal masking is unavailable.
adapt("llvm/lib/Support/Unix/Process.inc", [
    ("std::error_code Process::SafelyCloseFileDescriptor(int FD) {",
     """std::error_code Process::SafelyCloseFileDescriptor(int FD) {
  return ::close(FD) == -1 ? errnoAsErrorCode() : std::error_code();"""),
])
adapt("llvm/lib/Support/Unix/Signals.inc", [
    ("static void RegisterHandlers() { // Not signal-safe.",
     "static void RegisterHandlers() { return;"),
    ("void sys::unregisterHandlers() {", "void sys::unregisterHandlers() { return;"),
])
adapt("llvm/lib/Support/Unix/Program.inc", [
    ("BitVector *AffinityMask, bool DetachProcess) {",
     """BitVector *AffinityMask, bool DetachProcess) {
  if (ErrMsg) *ErrMsg = "external programs are unavailable in this driver";
  return false;"""),
    ("  struct sigaction Act, Old;",
     """  if (ErrMsg) *ErrMsg = "no child process";
  return ProcessInfo();
  struct sigaction Act, Old;"""),
])

# The FAT layer excludes renames of open files. The SDK rename() also
# handles replacing a previous build. Leave it intact on a diagnostic.
adapt("llvm/lib/Support/Path.cpp", [
    ("  // Always try to close and rename.",
     """  if (close(FD) == -1)
    return errorCodeToError(errnoAsErrorCode());
  FD = -1;"""),
    ("""  if (RenameEC) {
    // If we can't rename, try to copy to work around cross-device link issues.
    RenameEC = sys::fs::copy_file(TmpName, Name);
    // If we can't rename or copy, discard the temporary file.
    if (RenameEC)
      remove(TmpName);
  }""", "  if (RenameEC) remove(TmpName);"),
    ("""  if (close(FD) == -1)
    return errorCodeToError(errnoAsErrorCode());
  FD = -1;

  return errorCodeToError(RenameEC);""", "  return errorCodeToError(RenameEC);"),
])
adapt("clang/lib/Frontend/CompilerInstance.cpp", [
    ("      if (!OF.Filename.empty())", "      else if (!OF.Filename.empty())"),
])

# cc1as normally opens the final path directly, truncating any previous
# object before the assembler parses its first instruction. Stage both
# streams, and publish the object last after their destructors have run.
adapt("clang/tools/driver/cc1as_main.cpp", [
    ("""  bool Failed = ExecuteAssemblerImpl(Opts, Diags);

  // Delete output file if there were errors.
  if (Failed) {
    if (Opts.OutputPath != "-")
      sys::fs::remove(Opts.OutputPath);
    if (!Opts.SplitDwarfOutput.empty() && Opts.SplitDwarfOutput != "-")
      sys::fs::remove(Opts.SplitDwarfOutput);
  }""",
     """  struct Output {
    std::string &Path;
    std::string Final;
  } Files[] = {{Opts.SplitDwarfOutput, {}}, {Opts.OutputPath, {}}};
  bool Failed = false;
  for (auto &File : Files) {
    if (File.Path.empty() || File.Path == "-") continue;
    SmallString<128> Temp;
    if (auto EC = sys::fs::createUniqueFile(File.Path + ".tmp%%%%%%%", Temp)) {
      Diags.Report(diag::err_fe_unable_to_open_output) << File.Path << EC.message();
      Failed = true;
      break;
    }
    File.Final = std::move(File.Path);
    File.Path = Temp.str().str();
  }
  Failed = Failed || ExecuteAssemblerImpl(Opts, Diags) || Diags.hasErrorOccurred();
  for (auto &File : Files) {
    if (File.Final.empty()) continue;
    if (!Failed) {
      if (auto EC = sys::fs::rename(File.Path, File.Final)) {
        Diags.Report(diag::err_fe_unable_to_open_output) << File.Final << EC.message();
        Failed = true;
      }
    }
    if (Failed) sys::fs::remove(File.Path);
    File.Path = std::move(File.Final);
  }"""),
])

# The guest has anonymous mappings only. Use LLVM's in-memory writer directly
# instead of allocating a FAT file, growing it and failing a shared mmap.
adapt("llvm/lib/Support/FileOutputBuffer.cpp", [
    ("""    if (Flags & F_no_mmap)
      return createInMemoryBuffer(Path, Size, Mode);
    else
      return createOnDiskBuffer(Path, Size, Mode);""",
     "    return createInMemoryBuffer(Path, Size, Mode);"),
    ("""    int FD;
    std::error_code EC;
    if (auto EC =
            openFileForWrite(FinalPath, FD, CD_CreateAlways, OF_None, Mode))
      return errorCodeToError(EC);
    raw_fd_ostream OS(FD, /*shouldClose=*/true, /*unbuffered=*/true);
    OS << StringRef((const char *)Buffer.base(), BufferSize);
    return Error::success();""",
     """    auto Temp = TempFile::create(FinalPath + ".tmp%%%%%%%", Mode);
    if (!Temp) return Temp.takeError();
    raw_fd_ostream OS(Temp->FD, /*shouldClose=*/false, /*unbuffered=*/true);
    OS << StringRef((const char *)Buffer.base(), BufferSize);
    if (OS.has_error()) {
      auto EC = OS.error();
      OS.clear_error();
      consumeError(Temp->discard());
      return errorCodeToError(EC);
    }
    return Temp->keep(FinalPath);"""),
])

# All ELF linking jobs execute serially. Use the linker's own per-invocation
# arena for allocations that would otherwise require a TLS segment.
adapt("lld/include/lld/Common/Memory.h", [
    ("  thread_local SpecificAlloc<T> instance;\n  return instance.alloc;",
     "  return getSpecificAllocSingleton<T>();"),
])
adapt("lld/Common/Filesystem.cpp", [
    ("void lld::unlinkAsync(StringRef path) {",
     "void lld::unlinkAsync(StringRef path) { return;"),
])

# The optional retry jitter and section shuffle do not require entropy. Do
# not expose a fake random_device, or alter LLVM's cryptographic random API.
adapt("llvm/include/llvm/Support/ExponentialBackoff.h", [
    ("std::random_device RandDev;", "std::minstd_rand RandDev;"),
])
adapt("lld/ELF/Writer.cpp", [
    ("std::mt19937 g(seed ? seed : std::random_device()());",
     "std::mt19937 g(seed ? seed : std::mt19937::default_seed);"),
])

# Use Clang's bare-metal linker job, which passes native ELF arguments to LLD
# instead of constructing a command line for a non-existent GCC driver.
adapt("clang/lib/Driver/ToolChains/BareMetal.cpp", [
    ("bool BareMetal::handlesTarget(const llvm::Triple &Triple) {",
     'bool BareMetal::handlesTarget(const llvm::Triple &Triple) {\n'
     '  if (Triple.str() == "x86_64-unknown-none-elf") return true;'),
])
adapt("clang/lib/Driver/ToolChains/BareMetal.h", [
    ("  ~BareMetal() override = default;",
     """  ~BareMetal() override = default;
  std::string getThreadModel() const override { return "single"; }
  bool isThreadModelSupported(llvm::StringRef model) const override {
    return model == "single";
  }"""),
])
# A linker job invokes the embedded LLD. Searching PATH for ld.lld would
# make -fuse-ld=lld depend on the optional command launcher. Also reject
# requests for a different executable instead of silently running LLD.
adapt("clang/lib/Driver/ToolChain.cpp", [
    ("  StringRef UseLinker = A ? A->getValue() : CLANG_DEFAULT_LINKER;",
     """  StringRef UseLinker = A ? A->getValue() : CLANG_DEFAULT_LINKER;
  if (getTriple().str() == "x86_64-unknown-none-elf") {
    if (A && UseLinker != "ld" && UseLinker != "lld" && !UseLinker.empty())
      getDriver().Diag(diag::err_drv_invalid_linker_name) << A->getAsString(Args);
    if (const Arg *P = Args.getLastArg(options::OPT_ld_path_EQ)) {
      StringRef Path = P->getValue();
      if (Path != "ld.lld" && Path != "/data/bin/ld.lld")
        getDriver().Diag(diag::err_drv_invalid_linker_name) << P->getAsString(Args);
    }
    if (LinkerIsLLD) *LinkerIsLLD = true;
    return "ld.lld";
  }"""),
])

manifest = OUTPUT / "files.json"
if manifest.exists():
    # Clang records the overlay path in depfiles. When a file is newly
    # redirected, Ninja still watches the original name until the next
    # compilation. Invalidate only those extracted build dependencies.
    old = {item["name"] for item in json.loads(manifest.read_text())["roots"]}
    new = {item["name"] for item in files}
    for name in new - old:
        Path(name).touch()
    for name in old - new:
        previous = Path(name).resolve()
        if previous.is_relative_to(SOURCE):
            dependency = OUTPUT / previous.relative_to(SOURCE)
            if dependency.is_file():
                dependency.touch()
write(manifest, json.dumps({"version": 0, "roots": files}, indent=2))
