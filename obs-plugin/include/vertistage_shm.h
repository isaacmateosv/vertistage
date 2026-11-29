// SPDX-License-Identifier: GPL-2.0-or-later
// Copyright (C) 2026 VertiStage contributors
/*
 * VertiStage shared-memory frame ring — reader-side definitions.
 *
 * Written by VertiStage (crates/vertistage-outputs/src/shm.rs), read by the OBS source plugin
 * and the macOS "VertiStage Camera" extension.
 *
 * Segment: POSIX shared memory "/vertistage-live" (macOS, Linux) or the named file mapping
 * "Local\vertistage-live" (Windows). Layout: a 128-byte header followed by SLOT_COUNT slots of
 * `slot_size` bytes, each holding one tightly packed BGRA8 frame (`stride` = width * 4).
 *
 * Reading protocol (sequence lock per slot):
 *   1. if (atomic_load(&closed)) -> unmap and reopen (the writer changed size or stopped)
 *   2. seq  = atomic_load_acquire(&frame_seq); if seq == 0 or seq == last_seen -> no new frame
 *   3. slot = atomic_load_acquire(&latest_slot) % VS_SHM_SLOT_COUNT
 *   4. s1 = atomic_load_acquire(&slot_seq[slot]); if (s1 & 1) -> retry (being written)
 *   5. copy slot_size bytes from HEADER_SIZE + slot * slot_size
 *   6. s2 = atomic_load_acquire(&slot_seq[slot]); if s1 != s2 -> retry, else frame = s1 / 2
 */
#ifndef VERTISTAGE_SHM_H
#define VERTISTAGE_SHM_H

#include <stdint.h>

#define VS_SHM_MAGIC 0x47545356u /* "VSTG" */
#define VS_SHM_VERSION 1u
#define VS_SHM_HEADER_SIZE 128u
#define VS_SHM_SLOT_COUNT 3u
#define VS_SHM_FORMAT_BGRA8 1u
#define VS_SHM_DEFAULT_NAME "vertistage-live"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct vs_shm_header {
    uint32_t magic;          /* VS_SHM_MAGIC once the writer finished initialising */
    uint32_t version;        /* VS_SHM_VERSION */
    uint32_t header_size;    /* VS_SHM_HEADER_SIZE */
    uint32_t slot_count;     /* VS_SHM_SLOT_COUNT */
    uint32_t width;
    uint32_t height;
    uint32_t stride;         /* bytes per row */
    uint32_t format;         /* VS_SHM_FORMAT_BGRA8 */
    uint64_t slot_size;      /* bytes per slot */
    uint64_t frame_seq;      /* atomic: newest complete frame, 0 = none */
    uint32_t latest_slot;    /* atomic: slot holding frame_seq */
    uint32_t closed;         /* atomic: 1 = reopen */
    uint64_t slot_seq[3];    /* atomic: 2*seq+1 while writing, 2*seq when complete */
    uint64_t slot_pts_ns[3]; /* presentation timestamps */
    uint32_t writer_pid;
    uint32_t reserved[5];
} vs_shm_header;

#ifdef __cplusplus
static_assert(sizeof(vs_shm_header) == VS_SHM_HEADER_SIZE, "header layout mismatch");
}
#else
_Static_assert(sizeof(vs_shm_header) == VS_SHM_HEADER_SIZE, "header layout mismatch");
#endif

#endif /* VERTISTAGE_SHM_H */
