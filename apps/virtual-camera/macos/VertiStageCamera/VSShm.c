#include "VSShm.h"

#include <fcntl.h>
#include <stdatomic.h>
#include <stdio.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

const void *vs_shm_map(const char *name, size_t *out_size)
{
    char path[64];
    if (snprintf(path, sizeof(path), "/%s", name) >= (int)sizeof(path))
        return NULL;
    int fd = shm_open(path, O_RDONLY, 0);
    if (fd < 0)
        return NULL;
    struct stat st;
    if (fstat(fd, &st) != 0 || st.st_size <= 0) {
        close(fd);
        return NULL;
    }
    void *base = mmap(NULL, (size_t)st.st_size, PROT_READ, MAP_SHARED, fd, 0);
    close(fd);
    if (base == MAP_FAILED)
        return NULL;
    *out_size = (size_t)st.st_size;
    return base;
}

void vs_shm_unmap(const void *base, size_t size)
{
    if (base)
        munmap((void *)base, size);
}

uint64_t vs_load_u64(const void *address)
{
    return atomic_load_explicit((const _Atomic uint64_t *)address, memory_order_acquire);
}

uint32_t vs_load_u32(const void *address)
{
    return atomic_load_explicit((const _Atomic uint32_t *)address, memory_order_acquire);
}
