// SPDX-License-Identifier: GPL-2.0-or-later
// Copyright (C) 2026 VertiStage contributors
#include "shm-reader.h"

#include <atomic>
#include <cstring>

#include "vertistage_shm.h"

#ifdef _WIN32
#include <windows.h>
#else
#include <fcntl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>
#endif

namespace {

template <typename T> T load_acquire(const T *field)
{
    return reinterpret_cast<const std::atomic<T> *>(field)->load(std::memory_order_acquire);
}

} // namespace

VsShmReader::VsShmReader(std::string name) : name_(std::move(name)) {}

VsShmReader::~VsShmReader()
{
    close();
}

bool VsShmReader::open()
{
#ifdef _WIN32
    std::string path = "Local\\" + name_;
    HANDLE mapping = OpenFileMappingA(FILE_MAP_READ, FALSE, path.c_str());
    if (!mapping)
        return false;
    void *view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
    if (!view) {
        CloseHandle(mapping);
        return false;
    }
    MEMORY_BASIC_INFORMATION info{};
    VirtualQuery(view, &info, sizeof(info));
    base_ = view;
    size_ = info.RegionSize;
    handle_ = reinterpret_cast<intptr_t>(mapping);
#else
    std::string path = "/" + name_;
    int fd = shm_open(path.c_str(), O_RDONLY, 0);
    if (fd < 0)
        return false;
    struct stat st {};
    if (fstat(fd, &st) != 0 || st.st_size < static_cast<off_t>(VS_SHM_HEADER_SIZE)) {
        ::close(fd);
        return false;
    }
    void *ptr = mmap(nullptr, static_cast<size_t>(st.st_size), PROT_READ, MAP_SHARED, fd, 0);
    if (ptr == MAP_FAILED) {
        ::close(fd);
        return false;
    }
    base_ = ptr;
    size_ = static_cast<size_t>(st.st_size);
    handle_ = fd;
#endif
    const auto *header = static_cast<const vs_shm_header *>(base_);
    const bool valid = load_acquire(&header->magic) == VS_SHM_MAGIC && header->version == VS_SHM_VERSION &&
                       header->header_size == VS_SHM_HEADER_SIZE && header->format == VS_SHM_FORMAT_BGRA8 &&
                       size_ >= VS_SHM_HEADER_SIZE + VS_SHM_SLOT_COUNT * header->slot_size;
    if (!valid) {
        close();
        return false;
    }
    last_seq_ = 0;
    return true;
}

void VsShmReader::close()
{
    if (!base_)
        return;
#ifdef _WIN32
    UnmapViewOfFile(base_);
    CloseHandle(reinterpret_cast<HANDLE>(handle_));
#else
    munmap(base_, size_);
    ::close(static_cast<int>(handle_));
#endif
    base_ = nullptr;
    size_ = 0;
    handle_ = -1;
}

bool VsShmReader::read_new(VsFrame &out)
{
    if (!base_ && !open())
        return false;
    const auto *header = static_cast<const vs_shm_header *>(base_);
    if (load_acquire(&header->closed) != 0) {
        close();
        return false;
    }
    for (int attempt = 0; attempt < 8; ++attempt) {
        const uint64_t seq = load_acquire(&header->frame_seq);
        if (seq == 0 || seq == last_seq_)
            return false;
        const uint32_t slot = load_acquire(&header->latest_slot) % VS_SHM_SLOT_COUNT;
        const uint64_t before = load_acquire(&header->slot_seq[slot]);
        if (before & 1u)
            continue;
        const size_t slot_size = static_cast<size_t>(header->slot_size);
        out.bgra.resize(slot_size);
        std::memcpy(out.bgra.data(), static_cast<const uint8_t *>(base_) + VS_SHM_HEADER_SIZE + slot * slot_size, slot_size);
        const uint64_t after = load_acquire(&header->slot_seq[slot]);
        if (before != after)
            continue;
        out.width = header->width;
        out.height = header->height;
        out.stride = header->stride;
        out.seq = before / 2;
        out.pts_ns = header->slot_pts_ns[slot];
        last_seq_ = out.seq;
        return true;
    }
    return false;
}
