// Thrower.vst3: a test instrument for stev issue #53. It lists one
// instrument class and throws a C++ exception at the stage named by the
// STEV_THROW_AT environment variable:
//
//   entry       bundleEntry
//   factory     GetPluginFactory
//   create      IPluginFactory::createInstance
//   initialize  IComponent::initialize
//   terminate   IComponent::terminate
//
// Unset (or anything else), nothing throws: the scan passes, and a load
// initialises the component, then fails because it has no IAudioProcessor.
// terminate prints "thrower: terminated" to stderr, so the log shows the
// failed load terminated it (#59).
// No VST3 SDK needed: the interfaces are declared by hand (macOS ABI).

#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <stdexcept>
#include <string>

typedef int32_t tresult;
typedef char TUID[16];
static const tresult kResultOk = 0, kNoInterface = -1, kResultFalse = 1,
                     kNotImplemented = 3;

// Big-endian byte order, as the SDK lays out a TUID on macOS.
#define UID(a, b, c, d)                                                        \
    {(char)((a) >> 24), (char)((a) >> 16), (char)((a) >> 8), (char)(a),        \
     (char)((b) >> 24), (char)((b) >> 16), (char)((b) >> 8), (char)(b),        \
     (char)((c) >> 24), (char)((c) >> 16), (char)((c) >> 8), (char)(c),        \
     (char)((d) >> 24), (char)((d) >> 16), (char)((d) >> 8), (char)(d)}

static const TUID FUnknown_iid = UID(0x00000000, 0x00000000, 0xC0000000, 0x00000046);
static const TUID IPluginBase_iid = UID(0x22888DDB, 0x156E45AE, 0x8358B348, 0x08190625);
static const TUID IPluginFactory_iid = UID(0x7A4D811C, 0x52114A1F, 0xAED9D2EE, 0x0B43BF9F);
static const TUID IPluginFactory2_iid = UID(0x0007B650, 0xF24B4C0B, 0xA464EDB9, 0xF00B2ABB);
static const TUID IComponent_iid = UID(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
static const TUID Thrower_cid = UID(0x5354E576, 0x54485257, 0x4F574552, 0x00000053);

static bool same(const char *a, const char *b) { return std::memcmp(a, b, 16) == 0; }

static void maybe_throw(const char *stage) {
    const char *at = std::getenv("STEV_THROW_AT");
    if (at && std::strcmp(at, stage) == 0) {
        std::fprintf(stderr, "thrower: throwing at %s\n", stage);
        throw std::runtime_error(std::string("thrower: ") + stage);
    }
}

struct PFactoryInfo { char vendor[64]; char url[256]; char email[128]; int32_t flags; };
struct PClassInfo { TUID cid; int32_t cardinality; char category[32]; char name[64]; };
struct PClassInfo2 {
    TUID cid; int32_t cardinality; char category[32]; char name[64];
    uint32_t classFlags; char subCategories[128]; char vendor[64];
    char version[64]; char sdkVersion[64];
};

class FUnknown {
  public:
    virtual tresult queryInterface(const TUID iid, void **obj) = 0;
    virtual uint32_t addRef() = 0;
    virtual uint32_t release() = 0;
};

// IPluginBase + IComponent, every method after initialize a stub.
class Component final : public FUnknown {
    uint32_t refs = 1;
  public:
    tresult queryInterface(const TUID iid, void **obj) override {
        if (same(iid, FUnknown_iid) || same(iid, IPluginBase_iid) || same(iid, IComponent_iid)) {
            addRef();
            *obj = this;
            return kResultOk;
        }
        *obj = nullptr;
        return kNoInterface;
    }
    uint32_t addRef() override { return ++refs; }
    uint32_t release() override {
        if (--refs == 0) { delete this; return 0; }
        return refs;
    }
    virtual tresult initialize(FUnknown *) {
        maybe_throw("initialize");
        return kResultOk;
    }
    virtual tresult terminate() {
        maybe_throw("terminate");
        std::fprintf(stderr, "thrower: terminated\n");
        return kResultOk;
    }
    virtual tresult getControllerClassId(TUID) { return kNotImplemented; }
    virtual tresult setIoMode(int32_t) { return kNotImplemented; }
    virtual int32_t getBusCount(int32_t, int32_t) { return 0; }
    virtual tresult getBusInfo(int32_t, int32_t, int32_t, void *) { return kResultFalse; }
    virtual tresult getRoutingInfo(void *, void *) { return kNotImplemented; }
    virtual tresult activateBus(int32_t, int32_t, int32_t, uint8_t) { return kResultFalse; }
    virtual tresult setActive(uint8_t) { return kResultOk; }
    virtual tresult setState(void *) { return kResultOk; }
    virtual tresult getState(void *) { return kResultOk; }
};

// IPluginFactory + IPluginFactory2: one instrument class.
class Factory : public FUnknown {
  public:
    tresult queryInterface(const TUID iid, void **obj) override {
        if (same(iid, FUnknown_iid) || same(iid, IPluginFactory_iid) || same(iid, IPluginFactory2_iid)) {
            *obj = this;
            return kResultOk;
        }
        *obj = nullptr;
        return kNoInterface;
    }
    uint32_t addRef() override { return 1; }
    uint32_t release() override { return 1; }
    virtual tresult getFactoryInfo(PFactoryInfo *info) {
        std::memset(info, 0, sizeof *info);
        std::strcpy(info->vendor, "Stev test");
        return kResultOk;
    }
    virtual int32_t countClasses() { return 1; }
    virtual tresult getClassInfo(int32_t index, PClassInfo *info) {
        if (index != 0) return kResultFalse;
        std::memset(info, 0, sizeof *info);
        std::memcpy(info->cid, Thrower_cid, 16);
        info->cardinality = 0x7FFFFFFF;
        std::strcpy(info->category, "Audio Module Class");
        std::strcpy(info->name, "Thrower");
        return kResultOk;
    }
    virtual tresult createInstance(const char *cid, const char *iid, void **obj) {
        maybe_throw("create");
        *obj = nullptr;
        if (!same(cid, Thrower_cid)) return kNoInterface;
        Component *component = new Component;
        tresult result = component->queryInterface(iid, obj);
        component->release();
        return result;
    }
    virtual tresult getClassInfo2(int32_t index, PClassInfo2 *info) {
        if (index != 0) return kResultFalse;
        std::memset(info, 0, sizeof *info);
        std::memcpy(info->cid, Thrower_cid, 16);
        info->cardinality = 0x7FFFFFFF;
        std::strcpy(info->category, "Audio Module Class");
        std::strcpy(info->name, "Thrower");
        std::strcpy(info->subCategories, "Instrument|Synth");
        std::strcpy(info->vendor, "Stev test");
        std::strcpy(info->version, "1.0.0");
        std::strcpy(info->sdkVersion, "VST 3.7");
        return kResultOk;
    }
};

static Factory factory;

extern "C" {
__attribute__((visibility("default"))) bool bundleEntry(void *) {
    maybe_throw("entry");
    return true;
}
__attribute__((visibility("default"))) bool bundleExit() { return true; }
__attribute__((visibility("default"))) FUnknown *GetPluginFactory() {
    maybe_throw("factory");
    return &factory;
}
}
