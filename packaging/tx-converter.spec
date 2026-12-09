Name:           tx-converter
Version:        %{_pkg_version}
Release:        1%{?dist}
Summary:        Multi-threaded VFX texture converter for Arnold, RenderMan (OIIO), and Houdini Karma

License:        MIT
URL:            https://github.com/Xaia/TX-Converter

# Prebuilt Rust release binary passed in via --define "_bin_path ..."
%global debug_package %{nil}
%define _build_id_links none

Requires:       glibc >= 2.34
Recommends:     OpenImageIO

%description
TX Converter is a fast, multi-threaded Rust desktop & CLI application for
converting VFX textures into tiled, mipmapped renderer formats:
- Arnold (.tx via maketx)
- RenderMan (.tex / .b2r via OpenImageIO oiiotool / maketx or legacy txmake)
- Houdini Karma (.rat via imaketx)

Includes automatic ACEScg / OCIO color-space detection, UDIM support,
incremental conversion queue, and scene texture parsing.

%install
rm -rf %{buildroot}
install -Dm755 "%{_bin_path}" "%{buildroot}%{_bindir}/tx-converter"
install -Dm644 "%{_src_dir}/txconverter_settings.json" "%{buildroot}%{_datadir}/tx-converter/txconverter_settings.json"
install -Dm644 "%{_src_dir}/packaging/tx-converter.desktop" "%{buildroot}%{_datadir}/applications/tx-converter.desktop"
install -Dm644 "%{_src_dir}/assets/logo.png" "%{buildroot}%{_datadir}/icons/hicolor/512x512/apps/tx-converter.png"
install -Dm644 "%{_src_dir}/README.md" "%{buildroot}%{_docdir}/tx-converter/README.md"

%files
%{_bindir}/tx-converter
%{_datadir}/tx-converter/txconverter_settings.json
%{_datadir}/applications/tx-converter.desktop
%{_datadir}/icons/hicolor/512x512/apps/tx-converter.png
%doc %{_docdir}/tx-converter/README.md

%changelog
* Wed Dec 09 2026 Xaia <xaia@users.noreply.github.com> - 2.0.0-1
- Complete Rust rewrite (egui/eframe UI + CLI)
- RenderMan 27/28 OpenImageIO parity (oiiotool/maketx + txmake fallback)
- Real OCIO v1/v2 config parser, UDIM-aware classifier, incremental queue
