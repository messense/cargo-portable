#include "clang-c/Platform.h"
#include "llvm/Config/llvm-config.h"
#include "llvm/Support/InitLLVM.h"
#include "llvm/Support/LLVMDriver.h"

int clang_main(int, char **, const llvm::ToolContext &);

extern "C" CINDEX_LINKAGE int
clang_portable_main(int argc, char **argv) {
  // Match the generated clang-driver.cpp, but only initialize the CLI when
  // the launcher invokes it, never when a build script loads the C API.
#if LLVM_VERSION_MAJOR >= 23
  llvm::InitLLVM init(argc, argv, /*InstallPipeSignalExitHandler=*/true,
                      /*NeedsPOSIXUtilitySignalHandling=*/true);
#else
  llvm::InitLLVM init(argc, argv);
#endif
  return clang_main(argc, argv, {argv[0], nullptr, false});
}
