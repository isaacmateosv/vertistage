// C shim for the camera extension: Swift cannot call the variadic shm_open(2) directly.
#ifndef VS_SHM_SHIM_H
#define VS_SHM_SHIM_H

#include <stddef.h>
#include <stdint.h>

/// Maps the named shared-memory segment read-only. Returns NULL on failure.
const void *vs_shm_map(const char *name, size_t *out_size);
/// Unmaps a segment returned by vs_shm_map.
void vs_shm_unmap(const void *base, size_t size);
/// Acquire-ordered loads used by the sequence-lock protocol.
uint64_t vs_load_u64(const void *address);
uint32_t vs_load_u32(const void *address);

#endif
