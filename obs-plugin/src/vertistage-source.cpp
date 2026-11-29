// SPDX-License-Identifier: GPL-2.0-or-later
// Copyright (C) 2026 VertiStage contributors
// VertiStage OBS source: an asynchronous video source fed from the VertiStage shared-memory
// frame ring. Add "VertiStage Live (shared memory)" to any scene; it shows the reframed 9:16
// output whenever VertiStage runs with the shared-memory output enabled.

#include <obs-module.h>
#include <util/platform.h>
#include <util/threading.h>

#include <atomic>
#include <memory>
#include <string>
#include <thread>

#include "shm-reader.h"
#include "vertistage_shm.h"

OBS_DECLARE_MODULE()
OBS_MODULE_USE_DEFAULT_LOCALE("vertistage-source", "en-US")

namespace {

constexpr const char *kSettingName = "shm_name";

struct VertiStageSource {
    obs_source_t *source = nullptr;
    std::string name;
    std::atomic<bool> running{false};
    std::thread worker;

    void start()
    {
        stop();
        running = true;
        worker = std::thread([this] { run(); });
    }

    void stop()
    {
        running = false;
        if (worker.joinable())
            worker.join();
    }

    void run()
    {
        VsShmReader reader(name);
        VsFrame frame;
        while (running) {
            if (!reader.read_new(frame)) {
                os_sleep_ms(2);
                continue;
            }
            obs_source_frame out = {};
            out.data[0] = frame.bgra.data();
            out.linesize[0] = frame.stride;
            out.width = frame.width;
            out.height = frame.height;
            out.format = VIDEO_FORMAT_BGRA;
            out.timestamp = os_gettime_ns();
            obs_source_output_video(source, &out);
        }
        obs_source_output_video(source, nullptr);
    }
};

const char *vs_get_name(void *)
{
    return obs_module_text("VertiStageSource");
}

void *vs_create(obs_data_t *settings, obs_source_t *source)
{
    auto *data = new VertiStageSource();
    data->source = source;
    data->name = obs_data_get_string(settings, kSettingName);
    data->start();
    return data;
}

void vs_destroy(void *ptr)
{
    auto *data = static_cast<VertiStageSource *>(ptr);
    data->stop();
    delete data;
}

void vs_update(void *ptr, obs_data_t *settings)
{
    auto *data = static_cast<VertiStageSource *>(ptr);
    std::string name = obs_data_get_string(settings, kSettingName);
    if (name != data->name) {
        data->name = name;
        data->start();
    }
}

void vs_defaults(obs_data_t *settings)
{
    obs_data_set_default_string(settings, kSettingName, VS_SHM_DEFAULT_NAME);
}

obs_properties_t *vs_properties(void *)
{
    obs_properties_t *props = obs_properties_create();
    obs_properties_add_text(props, kSettingName, obs_module_text("SharedMemoryName"), OBS_TEXT_DEFAULT);
    return props;
}

} // namespace

bool obs_module_load(void)
{
    obs_source_info info = {};
    info.id = "vertistage_source";
    info.type = OBS_SOURCE_TYPE_INPUT;
    info.output_flags = OBS_SOURCE_ASYNC_VIDEO | OBS_SOURCE_DO_NOT_DUPLICATE;
    info.get_name = vs_get_name;
    info.create = vs_create;
    info.destroy = vs_destroy;
    info.update = vs_update;
    info.get_defaults = vs_defaults;
    info.get_properties = vs_properties;
    info.icon_type = OBS_ICON_TYPE_CAMERA;
    obs_register_source(&info);
    return true;
}
