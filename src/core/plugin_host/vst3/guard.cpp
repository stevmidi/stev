// The C++ half of `guard.rs`: each function calls one VST3 entry point
// inside `try`, so a C++ exception the plugin lets escape is caught here,
// before it reaches a Rust frame, where it would abort the app (#53).
//
// Every function returns true when the call returned normally, with its
// result in `out`, and false when it threw, with the exception's type and
// `what()` written into `thrown`. None of them throws: whatever the plugin
// throws ends here.

#include <cstdint>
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

namespace {

// Writes the exception being handled into `thrown`: its readable type
// (`std::runtime_error`, `int`, or "unknown exception" when the runtime
// cannot say), then `message` if there is one. Only valid inside a handler.
void describe(const char *message, Thrown *thrown) {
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

// Runs `call`, catching anything it throws.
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

} // namespace

typedef int32_t tresult;

extern "C" {

// `bool bundleEntry(CFBundleRef)`.
bool stev_vst3_bundle_entry(bool (*entry)(void *), void *bundle, bool *out,
                            Thrown *thrown) noexcept {
    return guarded([&] { *out = entry(bundle); }, thrown);
}

// `IPluginFactory* GetPluginFactory()`.
bool stev_vst3_get_factory(void *(*get_factory)(), void **out, Thrown *thrown) noexcept {
    return guarded([&] { *out = get_factory(); }, thrown);
}

// `IPluginFactory::createInstance(cid, iid, obj)`.
bool stev_vst3_create_instance(tresult (*create)(void *, const char *, const char *, void **),
                               void *factory, const char *cid, const char *iid, void **obj,
                               tresult *out, Thrown *thrown) noexcept {
    return guarded([&] { *out = create(factory, cid, iid, obj); }, thrown);
}

// `IPluginBase::initialize(context)`, for the component and the controller.
bool stev_vst3_initialize(tresult (*initialize)(void *, void *), void *self, void *context,
                          tresult *out, Thrown *thrown) noexcept {
    return guarded([&] { *out = initialize(self, context); }, thrown);
}

// `IAudioProcessor::setupProcessing(setup)`.
bool stev_vst3_setup_processing(tresult (*setup_processing)(void *, void *), void *self,
                                void *setup, tresult *out, Thrown *thrown) noexcept {
    return guarded([&] { *out = setup_processing(self, setup); }, thrown);
}

// `IComponent::setState(stream)`.
bool stev_vst3_component_state(tresult (*set_state)(void *, void *), void *component,
                               void *stream, tresult *out, Thrown *thrown) noexcept {
    return guarded([&] { *out = set_state(component, stream); }, thrown);
}

// `IEditController::setComponentState(stream)` or `setState(stream)`.
bool stev_vst3_controller_state(tresult (*set_state)(void *, void *), void *controller,
                                void *stream, tresult *out, Thrown *thrown) noexcept {
    return guarded([&] { *out = set_state(controller, stream); }, thrown);
}

// `IPluginBase::terminate()`, for the controller and the component.
bool stev_vst3_terminate(tresult (*terminate)(void *), void *self, tresult *out,
                         Thrown *thrown) noexcept {
    return guarded([&] { *out = terminate(self); }, thrown);
}

// `IComponent::setActive(state)`.
bool stev_vst3_set_active(tresult (*set_active)(void *, uint8_t), void *self, uint8_t state,
                          tresult *out, Thrown *thrown) noexcept {
    return guarded([&] { *out = set_active(self, state); }, thrown);
}

} // extern "C"
