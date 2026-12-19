// Apple Clang forwards <stddef.h> to musl even in freestanding builds.
// The bundled builtins only need the target's size_t.
typedef __SIZE_TYPE__ size_t;
