# AppImage runtime

The [Bookworm packaging check](../ci.sh) builds the type-2 runtime from AppImage/type2-runtime `dd6cebedcbddde9c82f89b011e8e1d40b6e43868` and squashfuse `0.5.2`. [`tools.sh`](tools.sh) verifies both source digests and builds a native x86-64 or AArch64 runtime with Clang. It removes the upstream static-runtime marker, links squashfuse statically, and links FUSE 3, zstd, zlib, and libc dynamically. The upstream `--appimage-help` text refers to its static build; see the included notices for this build's linkage.

The pinned `appimagetool` executable is a build tool only and is not included. The assembled AppImage includes the application notices, the exact upstream licenses in `usr/share/doc/mqtt-explorer-next/APPIMAGE-RUNTIME-NOTICES`, and the Adwaita icon notice. The notices link to the exact upstream source archives. FUSE, zstd, zlib, and libc are provided by the host, not copied into the AppImage.

CI checks the runtime architecture, extracts the image, compares the embedded executable with the native Bookworm build, and invokes it in extract-and-run mode. Run `bash packaging/linux/ci.sh debian ARCH` in the disposable Bookworm container configured in the [packaging workflow](../../../.github/workflows/packaging.yml) to repeat this check. It does not exercise a FUSE mount.
