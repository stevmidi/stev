// The C++ half of `guard.rs`: each function calls one VST3 entry point
// inside `try`, so a C++ exception the plugin lets escape is caught here,
// before it reaches a Rust frame, where it would abort the app (#53).
//
// Every function returns true when the call returned normally, with its
// result in `out`, and false when it threw, with the exception's type and
// `what()` written into `what` (NUL-terminated, cut to `what_len`). None of
// them throws (`noexcept`): whatever the plugin throws ends here.

#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cxxabi.h>
#include <exception>
#include <typeinfo>

namespace {

// The thrown type's readable name: `std::runtime_error`, `int`, or
// "unknown exception" when the runtime cannot say. Only valid inside a
// handler.
void describe(const char *message, char *what, size_t what_len) {
    if (what == nullptr || what_len == 0) {
        return;
    }
    const std::type_info *type = abi::__cxa_current_exception_type();
    char *demangled = nullptr;
    const char *name = "unknown exception";
    if (type != nullptr) {
        int status = 0;
        demangled = abi::__cxa_demangle(type->name(), nullptr, nullptr, &status);
        name = status == 0 && demangled != nullptr ? demangled : type->name();
    }
    if (message != nullptr) {
        std::snprintf(what, what_len, "%s: %s", name, message);
    } else {
        std::snprintf(what, what_len, "%s", name);
    }
    std::free(demangled);
}

// Runs `call`, catching anything it throws.
template <typename Call>
bool guarded(Call call, char *what, size_t what_len) noexcept {
    try {
        call();
        return true;
    } catch (const std::exception &e) {
        describe(e.what(), what, what_len);
    } catch (...) {
        describe(nullptr, what, what_len);
    }
    return false;
}

} // namespace

typedef int32_t tresult;

extern "C" {

// `bool bundleEntry(CFBundleRef)`.
bool stev_vst3_bundle_entry(bool (*entry)(void *), void *bundle, bool *out,
                            char *what, size_t what_len) noexcept {
    return guarded([&] { *out = entry(bundle); }, what, what_len);
}

// `IPluginFactory* GetPluginFactory()`.
bool stev_vst3_get_factory(void *(*get_factory)(), void **out, char *what,
                           size_t what_len) noexcept {
    return guarded([&] { *out = get_factory(); }, what, what_len);
}

// `IPluginFactory::createInstance(cid, iid, obj)`.
bool stev_vst3_create_instance(tresult (*create)(void *, const char *, const char *, void **),
                               void *factory, const char *cid, const char *iid, void **obj,
                               tresult *out, char *what, size_t what_len) noexcept {
    return guarded([&] { *out = create(factory, cid, iid, obj); }, what, what_len);
}

// `IPluginBase::initialize(context)`, for the component and the controller.
bool stev_vst3_initialize(tresult (*initialize)(void *, void *), void *self, void *context,
                          tresult *out, char *what, size_t what_len) noexcept {
    return guarded([&] { *out = initialize(self, context); }, what, what_len);
}

// `IAudioProcessor::setupProcessing(setup)`.
bool stev_vst3_setup_processing(tresult (*setup_processing)(void *, void *), void *self,
                                void *setup, tresult *out, char *what,
                                size_t what_len) noexcept {
    return guarded([&] { *out = setup_processing(self, setup); }, what, what_len);
}

// `IComponent::setActive(state)`.
bool stev_vst3_set_active(tresult (*set_active)(void *, uint8_t), void *self, uint8_t state,
                          tresult *out, char *what, size_t what_len) noexcept {
    return guarded([&] { *out = set_active(self, state); }, what, what_len);
}

} // extern "C"
