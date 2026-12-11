# Thrower.vst3

A test instrument that throws a C++ exception while it loads, for issue #53
(a plugin that throws while loading closes Stev). It lists one instrument
class, **Thrower**, and throws `std::runtime_error("thrower: <stage>")` at
the stage named by `STEV_THROW_AT`:

| `STEV_THROW_AT` | Throws in |
|---|---|
| `entry` | `bundleEntry` (FM8's failure, #53) |
| `factory` | `GetPluginFactory` |
| `create` | `IPluginFactory::createInstance` |
| `initialize` | `IComponent::initialize` |

With the variable unset nothing throws: the scan passes, and putting it on
a track fails cleanly at `initialize` ("failed to initialize"), which shows
the load reached the plugin. It never makes sound. No VST3 SDK is needed:
the interfaces are declared by hand for the macOS ABI. It prints
`thrower: throwing at <stage>` to stderr before each throw.

## Building

```sh
fixtures/plugins/thrower/build.sh            # into target/thrower/
fixtures/plugins/thrower/build.sh --check    # and run the smoke loader
fixtures/plugins/thrower/build.sh --install  # and copy to ~/Library/Audio/Plug-Ins/VST3/
```

Needs the Xcode command-line tools (`clang++`, `codesign`).

## Reproducing #53

The variable reaches Stev only when it is started from a terminal, not from
Finder.

1. Start Stev without the variable and let it scan. **Thrower** shows in
   the plugin picker.
2. Quit, start it with a stage, e.g. `STEV_THROW_AT=create cargo run --release`,
   and put Thrower on a track. Unguarded, Stev aborts with
   `Rust cannot catch foreign exceptions`; guarded, the track says it could
   not load, the log has the exception's text, and Stev keeps running.

The scan cache is keyed on the bundle's modification time, so with
`entry` or `factory` set the cached scan stands and the throw happens in
the app's own load. If the bundle is rebuilt while the variable is set, the
scan child crashes instead and Thrower drops out of the picker; start once
without it to bring it back.

To remove it: `rm -rf ~/Library/Audio/Plug-Ins/VST3/Thrower.vst3`.
