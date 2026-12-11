// Plugin calls that throw, for `guard.rs`'s tests, each shaped as
// `bundleEntry`. Its own object file in the guard's static library, so only
// the test build, which names these symbols, links it: the app never carries
// them.

#include <stdexcept>

extern "C" {

// Throws `std::runtime_error("boom")`.
bool stev_test_throws_runtime_error(void *) {
    throw std::runtime_error("boom");
}

// Throws an `int`, no `std::exception`.
bool stev_test_throws_int(void *) {
    throw 42;
}

// Returns true without throwing.
bool stev_test_returns_true(void *) {
    return true;
}

} // extern "C"
