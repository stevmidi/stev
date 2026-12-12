// What the plugin formats' C++ shims share (`vst3/guard.cpp`,
// `clap/guard.cpp`): calling into a plugin inside `try`, and describing what
// it threw, since Rust cannot catch a C++ exception (#53, #58).

#pragma once

#include <cstdio>
#include <cstdlib>
#include <cxxabi.h>
#include <exception>
#include <typeinfo>

// What a plugin threw, NUL-terminated and cut to fit; `guard.rs`'s `Thrown`,
// whose `THROWN_LEN` this size must match.
struct Thrown {
    char text[512];
};

namespace stev_guard {

// Writes the exception being handled into `thrown`: its readable type
// (`std::runtime_error`, `int`, or "unknown exception" when the runtime
// cannot say), then `message` if there is one. Only valid inside a handler.
inline void describe(const char *message, Thrown *thrown) {
    const std::type_info *type = abi::__cxa_current_exception_type();
    char *demangled = nullptr;
    const char *name = "unknown exception";
    if (type != nullptr) {
        int status = 0;
        demangled = abi::__cxa_demangle(type->name(), nullptr, nullptr, &status);
        name = status == 0 && demangled != nullptr ? demangled : type->name();
    }
    if (message != nullptr) {
        std::snprintf(thrown->text, sizeof thrown->text, "%s: %s", name, message);
    } else {
        std::snprintf(thrown->text, sizeof thrown->text, "%s", name);
    }
    std::free(demangled);
}

// Runs `call`, catching anything it throws: true when it returned, false
// when it threw, with the throw described in `thrown`.
template <typename Call>
bool guarded(Call call, Thrown *thrown) noexcept {
    try {
        call();
        return true;
    } catch (const std::exception &e) {
        describe(e.what(), thrown);
    } catch (...) {
        describe(nullptr, thrown);
    }
    return false;
}

} // namespace stev_guard
