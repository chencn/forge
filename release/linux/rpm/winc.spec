# RPM package for Fedora, RHEL 8 and newer, and openSUSE Tumbleweed: wraps the binaries already built on the
# release runner, it does not compile. `package.sh` passes `winc_version` and `winc_files`.
Name:           winc
Version:        %{winc_version}
Release:        1
Summary:        A lighter, faster desktop code editor
License:        GPL-3.0-or-later
URL:            https://winc.si
ExclusiveArch:  x86_64 aarch64

# Libraries linked at build time (glibc and its symbol versions, libgcc) are found by rpmbuild. The
# window system libraries are loaded at run time and are named here by soname, which Fedora and
# openSUSE both provide under different package names.
Requires:       fontconfig
Requires:       libX11.so.6()(64bit)
Requires:       libX11-xcb.so.1()(64bit)
Requires:       libxcb.so.1()(64bit)
Requires:       libXcursor.so.1()(64bit)
Requires:       libXi.so.6()(64bit)
Requires:       libXrandr.so.2()(64bit)
Requires:       libxkbcommon.so.0()(64bit)
Requires:       libxkbcommon-x11.so.0()(64bit)
Requires:       libwayland-client.so.0()(64bit)
Recommends:     (dejavu-sans-fonts or dejavu-fonts)
# pdfinfo and pdftoppm render the PDF preview. Fedora calls the package poppler-utils, openSUSE
# poppler-tools.
Recommends:     (poppler-utils or poppler-tools)

# Ship the release binaries as built: no stripping and no debug package.
%global debug_package %{nil}
# There is no %changelog to take a build date from; the release notes live on winc.si.
%global source_date_epoch_from_changelog 0
%global __os_install_post %{nil}
%global _build_id_links none

%description
A native Rust editor with its own rendering engine, Git integration and terminal.

%install
src=%{winc_files}
install -Dm755 "$src/winc" "$src/winc-pty" -t %{buildroot}%{_bindir}
install -Dm644 "$src/winc.desktop" "$src/winc-url-handler.desktop" \
  -t %{buildroot}%{_datadir}/applications
install -Dm644 "$src/winc.png" %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/winc.png
install -Dm644 "$src/winc.xml" %{buildroot}%{_datadir}/mime/packages/winc.xml
install -Dm644 "$src/project.svg" \
  %{buildroot}%{_datadir}/icons/hicolor/scalable/mimetypes/application-x-forge-project.svg
install -Dm644 "$src/winc-open-file.desktop" "$src/winc-open-folder.desktop" \
  -t %{buildroot}%{_datadir}/kio/servicemenus
install -Dm644 "$src"/winc-open-*.nemo_action -t %{buildroot}%{_datadir}/nemo/actions
# Forge 不带 LICENSE/NOTICE（既定决定）；存在才装，缺失不报错。
for doc in LICENSE NOTICE; do
  if [ -f "$src/$doc" ]; then install -Dm644 "$src/$doc" -t %{buildroot}%{_datadir}/licenses/winc; fi
done

%files
%{_bindir}/winc
%{_bindir}/winc-pty
%{_datadir}/applications/winc.desktop
%{_datadir}/applications/winc-url-handler.desktop
%{_datadir}/icons/hicolor/256x256/apps/winc.png
%{_datadir}/mime/packages/winc.xml
%{_datadir}/icons/hicolor/scalable/mimetypes/application-x-forge-project.svg
%{_datadir}/kio/servicemenus/winc-open-file.desktop
%{_datadir}/kio/servicemenus/winc-open-folder.desktop
%{_datadir}/nemo/actions/winc-open-*.nemo_action
%license %{_datadir}/licenses/winc/LICENSE
