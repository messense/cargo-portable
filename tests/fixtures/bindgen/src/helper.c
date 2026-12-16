#include "../wrapper.h"

size_t header_probe_size(void) {
    return sizeof(HeaderProbe);
}

uint32_t bindgen_sum(BindgenPair pair) {
    return pair.a + pair.b;
}

size_t bindgen_ptr_size(void) {
    return sizeof(void *);
}
