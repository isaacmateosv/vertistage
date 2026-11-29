// SPDX-License-Identifier: GPL-2.0-or-later
// Copyright (C) 2026 VertiStage contributors
// Reads frames from a running VertiStage shared-memory output and prints what it sees.
//   c++ -std=c++17 -Iobs-plugin/include obs-plugin/src/shm-reader.cpp obs-plugin/tests/shm_reader_probe.cpp -o shm_probe
//   ./shm_probe [name] [frames]
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <thread>

#include "../src/shm-reader.h"
#include "vertistage_shm.h"

int main(int argc, char **argv)
{
    const std::string name = argc > 1 ? argv[1] : VS_SHM_DEFAULT_NAME;
    const int wanted = argc > 2 ? std::atoi(argv[2]) : 10;
    VsShmReader reader(name);
    VsFrame frame;
    int got = 0;
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(20);
    while (got < wanted && std::chrono::steady_clock::now() < deadline) {
        if (reader.read_new(frame)) {
            ++got;
            const uint8_t *px = frame.bgra.data() + (frame.height / 2) * frame.stride + (frame.width / 2) * 4;
            std::printf("frame %llu %ux%u centre BGRA=%u,%u,%u,%u\n", static_cast<unsigned long long>(frame.seq), frame.width,
                        frame.height, px[0], px[1], px[2], px[3]);
        } else {
            std::this_thread::sleep_for(std::chrono::milliseconds(5));
        }
    }
    std::printf("%d/%d frames read\n", got, wanted);
    return got == wanted ? 0 : 1;
}
