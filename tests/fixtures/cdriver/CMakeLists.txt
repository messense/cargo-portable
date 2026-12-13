# Built by scripts/ci-test.sh with cargo-portable's wrappers as the compilers,
# so CMake's compiler checks (which link test programs) go through them.
cmake_minimum_required(VERSION 3.16)
project(cdriver C CXX)
add_executable(cdriver main.cpp util.c)
