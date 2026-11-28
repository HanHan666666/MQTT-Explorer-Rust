{ pkgs ? import <nixpkgs> { }, stage, version }:

pkgs.stdenv.mkDerivation {
  pname = "mqtt-explorer-next";
  inherit version;
  src = stage;
  dontUnpack = true;

  nativeBuildInputs = [ pkgs.autoPatchelfHook pkgs.makeWrapper ];
  buildInputs = with pkgs; [
    alsa-lib
    dbus
    fontconfig
    freetype
    libGL
    libxkbcommon
    xorg.libxcb
    xorg.libX11
    openssl
    stdenv.cc.cc.lib
    vulkan-loader
    wayland
  ];

  installPhase = ''
    runHook preInstall
    mkdir -p "$out"
    cp -R "$src/usr/." "$out/"
    chmod -R u+w "$out"
    wrapProgram "$out/bin/mqtt-explorer-next" \
      --prefix LD_LIBRARY_PATH : "${pkgs.lib.makeLibraryPath (with pkgs; [ libGL vulkan-loader wayland libxkbcommon ])}:/run/opengl-driver/lib"
    runHook postInstall
  '';
}
