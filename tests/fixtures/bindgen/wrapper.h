#include <stddef.h>
#include <stdint.h>
#ifdef _WIN32
#include <Windows.h>
#endif

typedef struct {
    uint32_t a;
    uint32_t b;
} BindgenPair;

// Make a host/target header mismatch observable without passing a mismatched struct.
#ifdef __GLIBC__
typedef uint8_t HeaderProbe[__GLIBC_MINOR__ + 1];
#else
typedef uint8_t HeaderProbe[1];
#endif
size_t header_probe_size(void);
uint32_t bindgen_sum(BindgenPair pair);
size_t bindgen_ptr_size(void);
