// The CLAP structs the shim (`guard.cpp`) and its test plugin
// (`guard_test.cpp`) use, declared by hand as the C ABI fixes them: no CLAP
// header is needed.

#pragma once

#include <cstdint>

// `clap_plugin_factory`.
struct PluginFactory {
    uint32_t (*get_plugin_count)(const PluginFactory *);
    const void *(*get_plugin_descriptor)(const PluginFactory *, uint32_t);
    const void *(*create_plugin)(const PluginFactory *, const void *host, const char *plugin_id);
};

// `CLAP_PLUGIN_FACTORY_ID`.
inline constexpr const char *PLUGIN_FACTORY_ID = "clap.plugin-factory";
