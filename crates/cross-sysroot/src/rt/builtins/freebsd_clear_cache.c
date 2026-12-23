// FreeBSD 14+ implements SYNC_CORE with fence.i on the CPUs active in this
// address space. Registration is idempotent and belongs to the process.
#include <sys/membarrier.h>

void __clear_cache(void *start, void *end) {
  if (membarrier(MEMBARRIER_CMD_REGISTER_PRIVATE_EXPEDITED_SYNC_CORE, 0, 0) ||
      membarrier(MEMBARRIER_CMD_PRIVATE_EXPEDITED_SYNC_CORE, 0, 0))
    __asm__ volatile("fence.i" ::: "memory");
}
