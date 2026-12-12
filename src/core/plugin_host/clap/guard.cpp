// The C++ half of `guard.rs`: trampolines that stand in for a CLAP bundle's
// entry and plugin factory, so `clack-host`'s calls into them reach the
// plugin from inside `try`, and a C++ exception it lets escape is caught
// here, before it reaches a Rust frame, where it would abort the app (#58).
// See `docs/670-clap-throw-guard.md`.
//
// A trampoline that catches returns what the call returns for a failure
// (false, or null) and keeps the throw in a thread-local, which `guard.rs`
// reads right after the `clack-host` call that led to it. None of them
// throws: whatever the plugin throws ends here.
//
// The CLAP structs are declared by hand, as their C ABI fixes them: no
// header beyond the standard library is needed.

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <mutex>
#include <utility>

#include "../guard.hpp"

using stev_guard::guarded;

namespace {

// `clap_plugin_factory`.
struct PluginFactory {
    uint32_t (*get_plugin_count)(const PluginFactory *);
    const void *(*get_plugin_descriptor)(const PluginFactory *, uint32_t);
    const void *(*create_plugin)(const PluginFactory *, const void *host, const char *plugin_id);
};

// `CLAP_PLUGIN_FACTORY_ID`.
const char *const PLUGIN_FACTORY_ID = "clap.plugin-factory";

typedef bool (*InitFn)(const char *);
typedef const void *(*GetFactoryFn)(const char *);

// The first throw since the last `stev_clap_take_thrown` on this thread: the
// call it came from and what was thrown.
thread_local const char *thrown_call = nullptr;
thread_local Thrown thrown_text;

// Runs `call` for the plugin's `name`d method, keeping its throw unless one
// is kept already: the first is the one that caused the rest.
template <typename Call>
bool caught(const char *name, Call call) noexcept {
    Thrown thrown{};
    if (guarded(call, &thrown)) {
        return true;
    }
    if (thrown_call == nullptr) {
        thrown_call = name;
        thrown_text = thrown;
    }
    return false;
}

// A plugin factory handed to `clack-host` in place of the plugin's own: a
// table of trampolines, then the original, which each trampoline finds
// through the `this` it is called with. Standard layout, the table first, so
// a pointer to the table is a pointer to the whole.
struct WrappedFactory {
    PluginFactory table;
    std::atomic<const PluginFactory *> original;
};

const PluginFactory *original_of(const PluginFactory *self) {
    return reinterpret_cast<const WrappedFactory *>(self)->original.load();
}

uint32_t factory_count(const PluginFactory *self) {
    const PluginFactory *original = original_of(self);
    uint32_t count = 0;
    if (original->get_plugin_count == nullptr ||
        !caught("get_plugin_count", [&] { count = original->get_plugin_count(original); })) {
        return 0;
    }
    return count;
}

const void *factory_descriptor(const PluginFactory *self, uint32_t index) {
    const PluginFactory *original = original_of(self);
    const void *descriptor = nullptr;
    if (original->get_plugin_descriptor == nullptr ||
        !caught("get_plugin_descriptor",
                [&] { descriptor = original->get_plugin_descriptor(original, index); })) {
        return nullptr;
    }
    return descriptor;
}

const void *factory_create(const PluginFactory *self, const void *host, const char *plugin_id) {
    const PluginFactory *original = original_of(self);
    const void *plugin = nullptr;
    if (original->create_plugin == nullptr ||
        !caught("create_plugin",
                [&] { plugin = original->create_plugin(original, host, plugin_id); })) {
        return nullptr;
    }
    return plugin;
}

// One bundle's originals, and the factory handed out in place of its own.
struct Slot {
    bool taken = false;
    // Whether the bundle's `init` threw: its library is then left mapped.
    std::atomic<bool> init_threw{false};
    InitFn init = nullptr;
    GetFactoryFn get_factory = nullptr;
    WrappedFactory factory{{factory_count, factory_descriptor, factory_create}, {nullptr}};
};

// More than any machine has CLAP bundles (`670` decision 3).
constexpr std::size_t SLOTS = 256;

std::array<Slot, SLOTS> slots;
// Guards `taken`; the rest of a slot is written by its claim, before its
// trampolines are handed out, and read by them after.
std::mutex slots_lock;

template <std::size_t N>
bool slot_init(const char *path) {
    Slot &slot = slots[N];
    bool ok = false;
    if (!caught("init", [&] { ok = slot.init(path); })) {
        slot.init_threw = true;
        return false;
    }
    return ok;
}

template <std::size_t N>
const void *slot_get_factory(const char *id) {
    Slot &slot = slots[N];
    const void *factory = nullptr;
    if (!caught("get_factory", [&] { factory = slot.get_factory(id); })) {
        return nullptr;
    }
    if (factory == nullptr || id == nullptr || std::strcmp(id, PLUGIN_FACTORY_ID) != 0) {
        return factory;
    }
    // The same pointer every time in practice: stored each time all the
    // same, so the wrapper never calls one the entry no longer hands out.
    slot.factory.original = static_cast<const PluginFactory *>(factory);
    return &slot.factory.table;
}

// Each slot's own pair of trampolines.
struct SlotFns {
    InitFn init;
    GetFactoryFn get_factory;
};

template <std::size_t... I>
constexpr std::array<SlotFns, sizeof...(I)> slot_fns(std::index_sequence<I...>) {
    return {{{slot_init<I>, slot_get_factory<I>}...}};
}

constexpr std::array<SlotFns, SLOTS> SLOT_FNS = slot_fns(std::make_index_sequence<SLOTS>{});

} // namespace

extern "C" {

// Claims a free slot for a bundle whose entry has `init` and `get_factory`,
// writing the slot's trampolines into `init_out` and `get_factory_out`.
// Returns the slot, or -1 when every slot is taken.
int32_t stev_clap_claim_slot(InitFn init, GetFactoryFn get_factory, InitFn *init_out,
                             GetFactoryFn *get_factory_out) noexcept {
    std::lock_guard<std::mutex> lock(slots_lock);
    for (std::size_t i = 0; i < SLOTS; i++) {
        Slot &slot = slots[i];
        if (slot.taken) {
            continue;
        }
        slot.taken = true;
        slot.init_threw = false;
        slot.init = init;
        slot.get_factory = get_factory;
        slot.factory.original = nullptr;
        *init_out = SLOT_FNS[i].init;
        *get_factory_out = SLOT_FNS[i].get_factory;
        return static_cast<int32_t>(i);
    }
    return -1;
}

// Frees a claimed slot, its trampolines no longer called. Returns whether
// the bundle's `init` threw.
bool stev_clap_release_slot(int32_t slot) noexcept {
    std::lock_guard<std::mutex> lock(slots_lock);
    Slot &freed = slots[static_cast<std::size_t>(slot)];
    freed.taken = false;
    return freed.init_threw;
}

// Moves this thread's kept throw into `call` and `thrown`, clearing it.
// Returns false, writing nothing, when nothing was kept.
bool stev_clap_take_thrown(const char **call, Thrown *thrown) noexcept {
    if (thrown_call == nullptr) {
        return false;
    }
    *call = thrown_call;
    *thrown = thrown_text;
    thrown_call = nullptr;
    return true;
}

} // extern "C"
