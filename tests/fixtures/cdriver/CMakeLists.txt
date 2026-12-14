# Built by scripts/ci-test.sh with cargo-portable's wrappers as the compilers,
# so CMake's compiler checks (which link test programs) go through them.
cmake_minimum_required(VERSION 3.16)
project(cdriver C CXX)
# The toolchain file roots find_* in the target's sysroot, which has no
# headers, so finding stdio.h means CMake searched the host.
find_path(CDRIVER_STDIO stdio.h)
if(CDRIVER_STDIO)
  message(FATAL_ERROR "find_path found the host's stdio.h in ${CDRIVER_STDIO}")
endif()
add_executable(cdriver main.cpp util.c)
