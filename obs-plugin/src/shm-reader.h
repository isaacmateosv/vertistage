// SPDX-License-Identifier: GPL-2.0-or-later
// Copyright (C) 2026 VertiStage contributors
// Cross-platform reader for the VertiStage shared-memory frame ring (see vertistage_shm.h).
#pragma once

#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

struct VsFrame {
    uint32_t width = 0;
    uint32_t height = 0;
    uint32_t stride = 0;
    uint64_t seq = 0;
    uint64_t pts_ns = 0;
    std::vector<uint8_t> bgra;
};

class VsShmReader {
public:
    explicit VsShmReader(std::string name);
    ~VsShmReader();
    VsShmReader(const VsShmReader &) = delete;
    VsShmReader &operator=(const VsShmReader &) = delete;

    // Copies the newest frame into `out` if it is newer than the last one read. Reconnects
    // transparently when VertiStage (re)starts or changes the output size.
    bool read_new(VsFrame &out);

private:
    bool open();
    void close();

    std::string name_;
    void *base_ = nullptr;
    size_t size_ = 0;
    intptr_t handle_ = -1;
    uint64_t last_seq_ = 0;
};
