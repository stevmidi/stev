// The C++ half of `guard.rs`: each function makes one `AudioUnit` call on
// the main thread inside `try`, so a C++ exception the plugin lets escape is
// caught here, before it reaches a Rust frame, where it would abort the app
// (`docs/680-audio-units.md` decision 9). Most AUv2 are built on Apple's SDK,
// which catches inside its own dispatch; this is for the rest.
//
// Every function returns true when the call returned normally, with its
// status in `out`, and false when it threw, with the exception's type and
// `what()` written into `thrown`. None of them throws.

#include <AudioToolbox/AudioToolbox.h>

#include "../guard.hpp"

using stev_guard::guarded;

extern "C" {

// `AudioComponentInstanceNew(component, &instance)`.
bool stev_au_instance_new(AudioComponent component, AudioComponentInstance *instance,
                          OSStatus *out, Thrown *thrown) noexcept {
    return guarded([&] { *out = AudioComponentInstanceNew(component, instance); }, thrown);
}

// `AudioUnitInitialize(unit)`.
bool stev_au_initialize(AudioUnit unit, OSStatus *out, Thrown *thrown) noexcept {
    return guarded([&] { *out = AudioUnitInitialize(unit); }, thrown);
}

// `AudioUnitUninitialize(unit)`.
bool stev_au_uninitialize(AudioUnit unit, OSStatus *out, Thrown *thrown) noexcept {
    return guarded([&] { *out = AudioUnitUninitialize(unit); }, thrown);
}

// `AudioComponentInstanceDispose(unit)`.
bool stev_au_dispose(AudioUnit unit, OSStatus *out, Thrown *thrown) noexcept {
    return guarded([&] { *out = AudioComponentInstanceDispose(unit); }, thrown);
}

// `AudioUnitSetProperty(unit, id, scope, element, data, size)`.
bool stev_au_set_property(AudioUnit unit, AudioUnitPropertyID id, AudioUnitScope scope,
                          AudioUnitElement element, const void *data, UInt32 size,
                          OSStatus *out, Thrown *thrown) noexcept {
    return guarded([&] { *out = AudioUnitSetProperty(unit, id, scope, element, data, size); },
                   thrown);
}

// `AudioUnitGetProperty(unit, id, scope, element, data, &size)`.
bool stev_au_get_property(AudioUnit unit, AudioUnitPropertyID id, AudioUnitScope scope,
                          AudioUnitElement element, void *data, UInt32 *size, OSStatus *out,
                          Thrown *thrown) noexcept {
    return guarded([&] { *out = AudioUnitGetProperty(unit, id, scope, element, data, size); },
                   thrown);
}

// `AudioUnitGetPropertyInfo(unit, id, scope, element, &size, nullptr)`.
bool stev_au_property_size(AudioUnit unit, AudioUnitPropertyID id, AudioUnitScope scope,
                           AudioUnitElement element, UInt32 *size, OSStatus *out,
                           Thrown *thrown) noexcept {
    return guarded(
        [&] { *out = AudioUnitGetPropertyInfo(unit, id, scope, element, size, nullptr); },
        thrown);
}

} // extern "C"
