// Plugin calls that throw, for `guard.rs`'s tests. Its own object file in
// the guard's static library, so only the test build, which names these
// symbols, links it: the app never carries them.

#include <cstdint>
#include <stdexcept>

extern "C" {

// Shaped as `IPluginBase::initialize`: throws `std::runtime_error("boom")`.
int32_t stev_test_throws_runtime_error(void *, void *) {
    throw std::runtime_error("boom");
}

// Shaped as `IPluginBase::initialize`: throws an `int`, no `std::exception`.
int32_t stev_test_throws_int(void *, void *) {
    throw 42;
}

// Shaped as `IPluginBase::initialize`: returns 7 without throwing.
int32_t stev_test_returns_seven(void *, void *) {
    return 7;
}

// Shaped as `bundleEntry`: throws `std::logic_error("no folder")`.
bool stev_test_entry_throws(void *) {
    throw std::logic_error("no folder");
}

} // extern "C"
