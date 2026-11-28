Name: mqtt-explorer-next
Version: %{app_version}
Release: 1
Summary: Native desktop MQTT client
License: CC-BY-ND-4.0
URL: https://github.com/HanHan666666/MQTT-Explorer-Next
Requires: ca-certificates, dbus-libs, fontconfig, freetype, libwayland-client, vulkan-loader

%description
Browse MQTT topics, inspect payloads and read local message history.

%install
mkdir -p "%{buildroot}%{_prefix}"
cp -a "%{app_stage}/usr/." "%{buildroot}%{_prefix}/"

%files
%{_bindir}/mqtt-explorer-next
%{_datadir}/applications/io.github.hanhan666666.MQTTExplorerNext.desktop
%{_docdir}/mqtt-explorer-next
