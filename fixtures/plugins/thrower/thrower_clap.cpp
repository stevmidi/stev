// Thrower.clap: a test instrument for stev issue #58. It lists one plugin
// and throws a C++ exception at the stage named by the STEV_THROW_AT
// environment variable:
//
//   entry       clap_plugin_entry.init
//   factory     clap_plugin_entry.get_factory
//   descriptor  clap_plugin_factory.get_plugin_descriptor
//   create      clap_plugin_factory.create_plugin
//   init        clap_plugin.init      (not caught by Stev: closes it)
//   activate    clap_plugin.activate  (not caught by Stev: closes it)
//
// Unset (or anything else), nothing throws: it loads as an instrument that
// never makes sound. No CLAP SDK needed: the structs are declared by hand,
// as the C ABI fixes them.

#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <stdexcept>
#include <string>

namespace {

struct clap_version {
    uint32_t major, minor, revision;
};

struct clap_plugin_descriptor {
    clap_version version;
    const char *id, *name, *vendor, *url, *manual_url, *support_url, *plugin_version,
        *description;
    const char *const *features;
};

struct clap_audio_buffer {
    float **data32;
    double **data64;
    uint32_t channel_count, latency;
    uint64_t constant_mask;
};

struct clap_process {
    int64_t steady_time;
    uint32_t frames_count;
    const void *transport;
    const clap_audio_buffer *audio_inputs;
    clap_audio_buffer *audio_outputs;
    uint32_t audio_inputs_count, audio_outputs_count;
    const void *in_events, *out_events;
};

struct clap_plugin {
    const clap_plugin_descriptor *desc;
    void *plugin_data;
    bool (*init)(const clap_plugin *);
    void (*destroy)(const clap_plugin *);
    bool (*activate)(const clap_plugin *, double, uint32_t, uint32_t);
    void (*deactivate)(const clap_plugin *);
    bool (*start_processing)(const clap_plugin *);
    void (*stop_processing)(const clap_plugin *);
    void (*reset)(const clap_plugin *);
    int32_t (*process)(const clap_plugin *, const clap_process *);
    const void *(*get_extension)(const clap_plugin *, const char *);
    void (*on_main_thread)(const clap_plugin *);
};

struct clap_plugin_factory {
    uint32_t (*get_plugin_count)(const clap_plugin_factory *);
    const clap_plugin_descriptor *(*get_plugin_descriptor)(const clap_plugin_factory *,
                                                            uint32_t);
    const clap_plugin *(*create_plugin)(const clap_plugin_factory *, const void *,
                                        const char *);
};

struct clap_plugin_entry {
    clap_version version;
    bool (*init)(const char *);
    void (*deinit)();
    const void *(*get_factory)(const char *);
};

const clap_version CLAP_VERSION = {1, 2, 0};
const int32_t CLAP_PROCESS_CONTINUE = 1;

void maybe_throw(const char *stage) {
    const char *at = std::getenv("STEV_THROW_AT");
    if (at && std::strcmp(at, stage) == 0) {
        std::fprintf(stderr, "thrower: throwing at %s\n", stage);
        throw std::runtime_error(std::string("thrower: ") + stage);
    }
}

const char *const FEATURES[] = {"instrument", nullptr};

const clap_plugin_descriptor DESCRIPTOR = {
    CLAP_VERSION,
    "com.stevmidi.test.thrower",
    "Thrower",
    "Stev",
    "",
    "",
    "",
    "1.0.0",
    "Throws at the stage STEV_THROW_AT names",
    FEATURES,
};

// Silence on every output channel.
int32_t process(const clap_plugin *, const clap_process *process) {
    for (uint32_t port = 0; port < process->audio_outputs_count; port++) {
        const clap_audio_buffer &buffer = process->audio_outputs[port];
        for (uint32_t channel = 0; channel < buffer.channel_count; channel++) {
            if (buffer.data32 != nullptr) {
                std::memset(buffer.data32[channel], 0, process->frames_count * sizeof(float));
            }
        }
    }
    return CLAP_PROCESS_CONTINUE;
}

const clap_plugin *create_plugin(const clap_plugin_factory *, const void *, const char *id) {
    maybe_throw("create");
    if (std::strcmp(id, DESCRIPTOR.id) != 0) {
        return nullptr;
    }
    clap_plugin *plugin = new clap_plugin{
        &DESCRIPTOR,
        nullptr,
        [](const clap_plugin *) {
            maybe_throw("init");
            return true;
        },
        [](const clap_plugin *plugin) { delete plugin; },
        [](const clap_plugin *, double, uint32_t, uint32_t) {
            maybe_throw("activate");
            return true;
        },
        [](const clap_plugin *) {},
        [](const clap_plugin *) { return true; },
        [](const clap_plugin *) {},
        [](const clap_plugin *) {},
        process,
        [](const clap_plugin *, const char *) -> const void * { return nullptr; },
        [](const clap_plugin *) {},
    };
    return plugin;
}

const clap_plugin_factory FACTORY = {
    [](const clap_plugin_factory *) -> uint32_t { return 1; },
    [](const clap_plugin_factory *, uint32_t index) -> const clap_plugin_descriptor * {
        maybe_throw("descriptor");
        return index == 0 ? &DESCRIPTOR : nullptr;
    },
    create_plugin,
};

} // namespace

extern "C" __attribute__((visibility("default"))) const clap_plugin_entry clap_entry = {
    CLAP_VERSION,
    [](const char *) {
        maybe_throw("entry");
        return true;
    },
    []() {},
    [](const char *id) -> const void * {
        maybe_throw("factory");
        return std::strcmp(id, "clap.plugin-factory") == 0 ? &FACTORY : nullptr;
    },
};
