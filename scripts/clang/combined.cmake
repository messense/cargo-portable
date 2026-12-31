# Included at the end of clang/tools/libclang/CMakeLists.txt in the scratch tree.
target_sources(libclang PRIVATE
  ../driver/driver.cpp
  ../driver/cc1_main.cpp
  ../driver/cc1as_main.cpp
  ../driver/cc1gen_reproducer_main.cpp
  portable/entry.cpp)
target_link_libraries(libclang PRIVATE clangCodeGen clangFrontendTool)
set_property(TARGET libclang PROPERTY VERSION)
set_property(TARGET libclang PROPERTY SOVERSION)
add_executable(portable-clang portable/main.c)
target_link_libraries(portable-clang PRIVATE libclang)
