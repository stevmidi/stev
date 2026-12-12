// Plugin code for `guard.rs`'s tests: CLAP entry functions that throw or
// return, and a plugin factory whose every method throws, so the tests go
// through the shim's real trampolines. Its own object file in the guard's
// static library, so only the test build, which names these symbols, links
// it: the app never carries them.

#include <cstdint>
#include <cstring>
#include <stdexcept>

namespace {

// `clap_plugin_factory`, every method throwing `std::runtime_error` naming
// itself.
struct PluginFactory {
    uint32_t (*get_plugin_count)(const PluginFactory *);
    const void *(*get_plugin_descriptor)(const PluginFactory *, uint32_t);
    const void *(*create_plugin)(const PluginFactory *, const void *, const char *);
};

const PluginFactory THROWING_FACTORY = {
    [](const PluginFactory *) -> uint32_t { throw std::runtime_error("get_plugin_count"); },
    [](const PluginFactory *, uint32_t) -> const void * {
        throw std::runtime_error("get_plugin_descriptor");
    },
    [](const PluginFactory *, const void *, const char *) -> const void * {
        throw std::runtime_error("create_plugin");
    },
};

// What `stev_test_clap_get_factory` returns for any other factory id.
const int OTHER_FACTORY = 0;

} // namespace

extern "C" {

// Throws `std::runtime_error("init")`, shaped as `init`.
bool stev_test_clap_init_throws(const char *) {
    throw std::runtime_error("init");
}

// Returns true, shaped as `init`.
bool stev_test_clap_init_returns(const char *) {
    return true;
}

// Throws `std::runtime_error("get_factory")`, shaped as `get_factory`.
const void *stev_test_clap_get_factory_throws(const char *) {
    throw std::runtime_error("get_factory");
}

// The throwing factory for the plugin factory id, the marker for any other.
const void *stev_test_clap_get_factory(const char *id) {
    if (std::strcmp(id, "clap.plugin-factory") == 0) {
        return &THROWING_FACTORY;
    }
    return &OTHER_FACTORY;
}

// The marker `stev_test_clap_get_factory` returns for other ids.
const void *stev_test_clap_other_factory() {
    return &OTHER_FACTORY;
}

} // extern "C"
