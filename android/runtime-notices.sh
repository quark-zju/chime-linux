#!/usr/bin/env bash
# Cargo's dependency graph omits the precompiled Rust sysroot.
set -euo pipefail
dest=${1:?output directory}
sysroot=$(rustc +stable --print sysroot)
docs=$sysroot/share/doc/rust
builtins=$sysroot/lib/rustlib/src/rust/library/compiler-builtins
if [[ ! -s "$builtins/LICENSE.txt" ]]; then
    echo 'Rust runtime notices require: rustup +stable component add rust-src' >&2
    exit 1
fi
version=$(rustc +stable -V)
{
    echo "$version"
    echo 'Rust Standard Library · std, core, alloc'
    echo 'Copyright The Rust Project Developers (https://thanks.rust-lang.org)'
    echo 'Apache-2.0 OR MIT, except as otherwise noted.'
    echo 'Full toolchain notices: assets/notices/COPYRIGHT-library.html'
    echo
    sed 's/<year> <copyright holders>/The Rust Project Developers/' "$docs/licenses/MIT.txt"
    echo
    cat "$docs/licenses/Apache-2.0.txt"
} > "$dest/rust-std.txt"
cp "$docs/COPYRIGHT-library.html" "$dest/"
{
    echo "$version"
    echo 'compiler_builtins · https://github.com/rust-lang/compiler-builtins'
    grep -m1 '^version =' "$builtins/compiler-builtins/Cargo.toml"
    grep -m1 '^license =' "$builtins/compiler-builtins/Cargo.toml"
    echo
    cat "$builtins/LICENSE.txt"
    echo
    cat "$builtins/libm/LICENSE.txt"
} > "$dest/compiler-builtins.txt"
