#!/bin/sh
# Writes THIRD-PARTY-LICENSES.html: the licenses of the Rust crates built into Couchfin, for
# the .deb (/usr/share/doc/couchfin/) and the release tarball. The release workflow runs it;
# to build a .deb by hand, run it first. Needs cargo-about:
#   cargo install cargo-about --locked --features cli
set -eu
cd "$(dirname "$0")/.."
cargo about generate --locked --fail \
    -c contrib/licenses/about.toml \
    -o THIRD-PARTY-LICENSES.html \
    contrib/licenses/about.hbs
echo "wrote THIRD-PARTY-LICENSES.html"
