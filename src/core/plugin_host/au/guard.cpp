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
#include <CoreGraphics/CGGeometry.h>
#include <objc/message.h>
#include <objc/runtime.h>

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

// `AudioUnitGetParameter(unit, id, scope, element, &value)`.
bool stev_au_get_parameter(AudioUnit unit, AudioUnitParameterID id, AudioUnitScope scope,
                           AudioUnitElement element, AudioUnitParameterValue *value,
                           OSStatus *out, Thrown *thrown) noexcept {
    return guarded([&] { *out = AudioUnitGetParameter(unit, id, scope, element, value); },
                   thrown);
}

// `AudioUnitSetParameter(unit, id, scope, element, value, 0)`.
bool stev_au_set_parameter(AudioUnit unit, AudioUnitParameterID id, AudioUnitScope scope,
                           AudioUnitElement element, AudioUnitParameterValue value,
                           OSStatus *out, Thrown *thrown) noexcept {
    return guarded([&] { *out = AudioUnitSetParameter(unit, id, scope, element, value, 0); },
                   thrown);
}

// `AUParameterListenerNotify(listener, sender, parameter)`: the plugin's own
// listeners, its editor among them, run inside it.
bool stev_au_notify(AUParameterListenerRef listener, void *sender,
                    const AudioUnitParameter *parameter, OSStatus *out,
                    Thrown *thrown) noexcept {
    return guarded([&] { *out = AUParameterListenerNotify(listener, sender, parameter); },
                   thrown);
}

// `[factory uiViewForAudioUnit:unit withSize:{0, 0}]`, the AUv2 Cocoa view
// factory's one method (`AUCocoaUIBase`), into `view` (autoreleased); the
// zero size asks for the view's default. Made
// through `objc_msgSend` with the method's own types. An Objective-C
// exception unwinds as a C++ one, so `guarded` catches it too.
bool stev_au_view_for(id factory, AudioUnit unit, id *view, Thrown *thrown) noexcept {
    return guarded(
        [&] {
            using ViewFor = id (*)(id, SEL, AudioUnit, CGSize);
            *view = reinterpret_cast<ViewFor>(objc_msgSend)(
                factory, sel_registerName("uiViewForAudioUnit:withSize:"), unit,
                CGSizeMake(0, 0));
        },
        thrown);
}

} // extern "C"
