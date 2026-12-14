#include <stddef.h>
#include <stdint.h>
#ifdef _WIN32
#include <Windows.h>
#endif

typedef struct {
    uint32_t a;
    uint32_t b;
} BindgenPair;

uint32_t bindgen_sum(BindgenPair pair);
size_t bindgen_ptr_size(void);
