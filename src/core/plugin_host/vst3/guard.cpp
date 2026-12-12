// The C++ half of `guard.rs`: each function calls one VST3 entry point
// inside `try`, so a C++ exception the plugin lets escape is caught here,
// before it reaches a Rust frame, where it would abort the app (#53).
//
// Every function returns true when the call returned normally, with its
// result in `out`, and false when it threw, with the exception's type and
// `what()` written into `thrown`. None of them throws: whatever the plugin
// throws ends here.

#include <cstdint>

#include "../guard.hpp"

using stev_guard::guarded;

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
