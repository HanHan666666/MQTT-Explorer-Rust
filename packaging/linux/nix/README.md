# Nix package

The release builder takes an existing x86-64 glibc staging tree with the user
guide, project license, and generated third-party notices. From the repository
root on an x86-64 Linux Docker host, substitute the path to that staging tree:

```sh
mkdir -p dist/nix
docker run --rm --platform linux/amd64 -v "$PWD:/source:ro" \
    -v "$PWD/dist/nix:/output" -w /source \
    nixos/nix@sha256:746280551ddc1c72177d1a597c05eacac86dfaa18d5d649bf86411278bcd5470 \
    bash packaging/linux/nix/package.sh /source/dist/linux-stage 0.1.2 /output
```

The builder uses Nix 2.36.0 and checksum-pinned Nixpkgs
`5b31ff946309736077f0c4ee23bb85d0a0a1c181`. It resolves signed runtime dependencies
from `cache.nixos.org`, tests the app-only export in a fresh store, and checks
`--version` in a temporary profile. It does not test graphical startup, launcher
integration or dynamically loaded graphics libraries.

`mqtt-explorer-rust-0.1.2-nix-x86_64-linux.tar.xz` includes installation
instructions. It contains only the app's store export and lists its exact runtime
dependencies, which users fetch from the signed Nix binary cache. It is not an
offline installer.
