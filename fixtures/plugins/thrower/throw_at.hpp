// What both throwers share: the throw at the stage STEV_THROW_AT names.

#pragma once

#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <stdexcept>
#include <string>

// Throws std::runtime_error("thrower: <stage>") when STEV_THROW_AT is
// `stage`, saying so on stderr first.
inline void maybe_throw(const char *stage) {
    const char *at = std::getenv("STEV_THROW_AT");
    if (at && std::strcmp(at, stage) == 0) {
        std::fprintf(stderr, "thrower: throwing at %s\n", stage);
        throw std::runtime_error(std::string("thrower: ") + stage);
    }
}
