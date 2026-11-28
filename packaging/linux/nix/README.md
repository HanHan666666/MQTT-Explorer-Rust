# Nix evaluation derivation

This local derivation takes an existing x86_64 glibc staging tree and relocates its ELF dependencies for Nix. On a Nix-enabled Linux machine, use an absolute staging path and the tested Nixpkgs revision:

```sh
nixpkgs=https://github.com/NixOS/nixpkgs/archive/5b31ff946309736077f0c4ee23bb85d0a0a1c181.tar.gz
nix-build packaging/linux/nix/default.nix -I "nixpkgs=$nixpkgs" \
    --arg stage /absolute/path/to/stage --argstr version 0.1.0
profile="$(mktemp -d)/profile"
nix-env --profile "$profile" --install "$(readlink -f result)"
"$profile/bin/mqtt-explorer-next" --version
```

On 2026-11-29, Nix 2.36.0 built the optimized Bookworm ELF with this NixOS 26.05 revision in a disposable x86_64 `nixos/nix` container (`--option sandbox false` for that container). Installation to the temporary profile preserved the desktop entry and both guides. The installed command printed `MQTT Explorer Next 0.1.0`, and glibc's loader resolved all linked libraries from the Nix store. This did not test graphical startup, launcher integration, or dynamically loaded graphics libraries.

In a graphical session with a working Vulkan driver, run `result/bin/mqtt-explorer-next --smoke-test --data-dir "$(mktemp -d)"`, then verify the desktop entry, graphics driver, portal, and Secret Service on the target system. No project license is asserted; see the [evaluation notice](../../EVALUATION.md).
