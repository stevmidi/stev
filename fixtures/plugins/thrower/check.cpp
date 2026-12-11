// Smoke loader for Thrower.vst3: maps the executable, runs bundleEntry,
// GetPluginFactory, countClasses and createInstance (with an unknown class),
// and catches what they throw. build.sh --check runs it once per stage.

#include <dlfcn.h>
#include <cstdio>
#include <exception>
int main(int, char **argv) {
    void *h = dlopen(argv[1], RTLD_NOW);
    if (!h) { std::printf("dlopen: %s\n", dlerror()); return 1; }
    auto entry = (bool (*)(void *))dlsym(h, "bundleEntry");
    auto getf = (void *(*)())dlsym(h, "GetPluginFactory");
    try {
        std::printf("entry=%d\n", entry(nullptr));
        void **f = (void **)getf();
        auto vt = *(void ***)f;
        auto count = (int (*)(void *))vt[4];
        std::printf("classes=%d\n", count(f));
        auto create = (int (*)(void *, const char *, const char *, void **))vt[6];
        void *obj = nullptr;
        char bad[16] = {};
        std::printf("create(bad cid)=%d\n", create(f, bad, bad, &obj));
    } catch (std::exception &e) { std::printf("caught: %s\n", e.what()); }
}
