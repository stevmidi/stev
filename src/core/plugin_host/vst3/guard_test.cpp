// Plugin code for `guard.rs`'s tests: entry points that throw, and a fake
// component whose vtable is laid out as `IComponent`'s, so the tests go
// through the real wrappers and their vtable reads. Its own object file in
// the guard's static library, so only the test build, which names these
// symbols, links it: the app never carries them.

#include <cstdint>
#include <stdexcept>

extern "C" {

// Throws `std::runtime_error("boom")`, shaped as `bundleEntry`.
bool stev_test_throws_runtime_error(void *) {
    throw std::runtime_error("boom");
}

// Throws an `int`, no `std::exception`, shaped as `bundleEntry`.
bool stev_test_throws_int(void *) {
    throw 42;
}

// Returns true without throwing, shaped as `bundleEntry`.
bool stev_test_returns_true(void *) {
    return true;
}

} // extern "C"

namespace {

typedef int32_t tresult;

// `FUnknown`, `IPluginBase` and `IComponent`'s methods in their vtable order,
// declared as an interface the way the VST3 headers do, so the fake below can
// be `final` (deleting it then needs no virtual destructor) without a
// `virtual` that newer clang calls unnecessary.
class IFakeComponent {
  public:
    virtual tresult queryInterface(const char *, void **) = 0;
    virtual uint32_t addRef() = 0;
    virtual uint32_t release() = 0;
    // IPluginBase
    virtual tresult initialize(void *) = 0;
    virtual tresult terminate() = 0;
    // IComponent
    virtual tresult getControllerClassId(char *) = 0;
    virtual tresult setIoMode(int32_t) = 0;
    virtual int32_t getBusCount(int32_t, int32_t) = 0;
    virtual tresult getBusInfo(int32_t, int32_t, int32_t, void *) = 0;
    virtual tresult getRoutingInfo(void *, void *) = 0;
    virtual tresult activateBus(int32_t, int32_t, int32_t, uint8_t) = 0;
    virtual tresult setActive(uint8_t) = 0;
    virtual tresult setState(void *) = 0;
    virtual tresult getState(void *) = 0;
};

// Each guarded method returns a value of its own, or throws `std::logic_error`
// naming itself when `throws` is set.
class FakeComponent final : public IFakeComponent {
  public:
    explicit FakeComponent(bool throws) : throws(throws) {}

    tresult queryInterface(const char *, void **) override { return -1; }
    uint32_t addRef() override { return 1; }
    uint32_t release() override { return 1; }
    tresult initialize(void *) override { return answer("initialize", 11); }
    tresult terminate() override {
        terminated++;
        return answer("terminate", 12);
    }
    tresult getControllerClassId(char *) override { return 3; }
    tresult setIoMode(int32_t) override { return 3; }
    int32_t getBusCount(int32_t, int32_t) override { return 0; }
    tresult getBusInfo(int32_t, int32_t, int32_t, void *) override { return 3; }
    tresult getRoutingInfo(void *, void *) override { return 3; }
    tresult activateBus(int32_t, int32_t, int32_t, uint8_t) override { return 3; }
    // 20 when deactivated, 21 when activated: shows the `TBool` arrived.
    tresult setActive(uint8_t state) override { return answer("setActive", 20 + state); }
    tresult setState(void *) override { return answer("setState", 13); }
    tresult getState(void *) override { return 3; }

  private:
    tresult answer(const char *method, tresult value) {
        if (throws) {
            throw std::logic_error(method);
        }
        return value;
    }

    bool throws;

  public:
    // How many times `terminate` was called, thrown or not.
    int32_t terminated = 0;
};

} // namespace

extern "C" {

// A fake component, throwing from every guarded method when `throws`.
void *stev_test_fake_component(bool throws) {
    return new FakeComponent(throws);
}

// How many times the fake's `terminate` was called.
int32_t stev_test_fake_terminated(void *component) {
    return static_cast<FakeComponent *>(component)->terminated;
}

// Frees what `stev_test_fake_component` made.
void stev_test_free_fake_component(void *component) {
    delete static_cast<FakeComponent *>(component);
}

} // extern "C"
