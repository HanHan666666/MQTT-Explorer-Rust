# Guix packaging status

A Guix package is deferred. The Guix `cargo-build-system` expects its Cargo dependencies as package inputs; the current locked dependency graph has not been converted or validated. A generic glibc executable also requires Guix-specific dynamic linker and library handling, so an archive wrapper would not demonstrate an installable package.

Reference: [Guix build systems](https://guix.gnu.org/manual/en/html_node/Build-Systems.html). Guix's official distribution requires free software, and the project's [CC BY-ND 4.0](../../../LICENSE) does not allow distribution of adaptations.
