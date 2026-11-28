# Gentoo packaging status

An installable ebuild is deferred until the pinned Rust toolchain, native library dependencies, and a target Gentoo build have been checked. A source ebuild should use Gentoo's `cargo` eclass with the locked crate sources and should be built and installed in a disposable Gentoo environment. Wrapping the common glibc stage in an ebuild would not establish compatibility with the target's selected libraries or toolchain. Any future distribution must account for the project's [CC BY-ND 4.0 license](../../../LICENSE).

References: [Gentoo cargo eclass](https://devmanual.gentoo.org/eclass-reference/cargo.eclass/index.html) and [ebuild metadata](https://devmanual.gentoo.org/eclass-reference/ebuild/). Local evaluation remains subject to `packaging/EVALUATION.md`.
