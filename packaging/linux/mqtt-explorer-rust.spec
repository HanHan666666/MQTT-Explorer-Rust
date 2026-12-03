Name: mqtt-explorer-rust
Version: %{app_version}
Release: 1
Summary: Native desktop MQTT client
License: CC-BY-ND-4.0
URL: https://github.com/HanHan666666/MQTT-Explorer-Rust
Requires: ca-certificates, dbus-libs, fontconfig, freetype, libwayland-client, vulkan-loader

%description
Browse MQTT topics, inspect payloads and read local message history.

%install
mkdir -p "%{buildroot}%{_prefix}"
cp -a "%{app_stage}/usr/." "%{buildroot}%{_prefix}/"

%files
%{_bindir}/mqtt-explorer-rust
%{_bindir}/mqtt-explorer-cli
%{_datadir}/applications/io.github.hanhan666666.MQTTExplorerRust.desktop
%{_datadir}/icons/hicolor/256x256/apps/io.github.hanhan666666.MQTTExplorerRust.png
%{_docdir}/mqtt-explorer-rust
