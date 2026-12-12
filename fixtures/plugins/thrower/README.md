# Thrower.vst3 and Thrower.clap

A test instrument that throws a C++ exception while it loads, for issue #53
(a plugin that throws while loading closes Stev), and that shows a failed
load terminating it, for issue #59. It lists one instrument
class, **Thrower**, and throws `std::runtime_error("thrower: <stage>")` at
the stage named by `STEV_THROW_AT`:

| `STEV_THROW_AT` | Throws in |
|---|---|
| `entry` | `bundleEntry` (FM8's failure, #53) |
| `factory` | `GetPluginFactory` |
| `create` | `IPluginFactory::createInstance` |
| `initialize` | `IComponent::initialize` |
| `terminate` | `IComponent::terminate` |

With the variable unset nothing throws: the scan passes, and putting it on
a track initialises it, then fails cleanly ("exposes no IAudioProcessor"),
which shows the load reached the plugin. `terminate` prints
`thrower: terminated` to stderr, so a failed load can be seen to terminate
what it initialised (#59). It never makes sound. No VST3 SDK is needed:
the interfaces are declared by hand for the macOS ABI. It prints
`thrower: throwing at <stage>` to stderr before each throw.

## Thrower.clap

The CLAP twin, for issue #58 (`docs/670-clap-throw-guard.md`). It lists one
instrument, **Thrower**, and throws `std::runtime_error("thrower: <stage>")`
at the stage `STEV_THROW_AT` names:

| `STEV_THROW_AT` | Throws in | Stev |
|---|---|---|
| `entry` | `clap_plugin_entry.init` | caught: the scan lists it as `threw` |
| `factory` | `clap_plugin_entry.get_factory` | caught: the scan lists it as `threw` |
| `descriptor` | `get_plugin_descriptor` | caught: the scan lists it, a load fails |
| `create` | `create_plugin` | caught: a load fails |
| `init` | `clap_plugin.init` | **not caught: closes Stev** |
| `activate` | `clap_plugin.activate` | **not caught: closes Stev** |

With the variable unset it loads as an instrument that never makes sound.
CLAP has no scan cache, so a stage set at launch is seen by the scan; set
`create`, `init` or `activate` to see a load. To remove it:
`rm -rf ~/Library/Audio/Plug-Ins/CLAP/Thrower.clap`.

## Building

```sh
fixtures/plugins/thrower/build.sh            # into target/thrower/
fixtures/plugins/thrower/build.sh --check    # and run the smoke loader
fixtures/plugins/thrower/build.sh --install  # and copy to ~/Library/Audio/Plug-Ins/VST3/ and CLAP/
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

The scan cache is keyed on the bundle's code file (its modification time
and size), so with `entry` or `factory` set the cached scan stands and the
throw happens in the app's own load. If the bundle is rebuilt while the
variable is set, the scan child catches the throw: Thrower drops out of the
picker, and the log says why (`vst3: scan of … failed: threw: …`) and, at
each later launch, that it is skipped (#54). Rebuild it and start once
without the variable to bring it back.

## Checking #59

Start Stev from a terminal without the variable and put Thrower on a
track: the track says it could not load, and stderr has
`thrower: terminated` after the load's error. With
`STEV_THROW_AT=terminate`, the log has the throw from `terminate` instead,
and Stev keeps running.

To remove it: `rm -rf ~/Library/Audio/Plug-Ins/VST3/Thrower.vst3`.
