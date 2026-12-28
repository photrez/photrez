%define debug_package %{nil}
%define _build_id_links none

Name:           photrez
Version:        %{photrez_version}
Release:        1%{?dist}
Summary:        Native layered image editor
License:        AGPL-3.0-or-later
URL:            https://photrez.github.io
BuildArch:      x86_64

%description
Photrez is a local-first native image editor written in Rust with GPUI.
It supports layered .ptz projects, raster images, shapes, text, blend modes,
and multi-format save and export.

%install
rm -rf %{buildroot}
mkdir -p %{buildroot}
cp -a %{photrez_stage}/* %{buildroot}/

%files
/usr/bin/photrez
/usr/share/applications/photrez.desktop
/usr/share/mime/packages/photrez.xml
/usr/share/icons/hicolor/128x128/apps/photrez.png
/usr/share/icons/hicolor/512x512/apps/photrez.png
/usr/share/icons/hicolor/scalable/apps/photrez.svg
%dir /usr/share/doc/photrez
%doc /usr/share/doc/photrez/LICENSE
%doc /usr/share/doc/photrez/NOTICE
%doc /usr/share/doc/photrez/THIRD_PARTY.md

%post
update-desktop-database /usr/share/applications >/dev/null 2>&1 || :
update-mime-database /usr/share/mime >/dev/null 2>&1 || :
gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor >/dev/null 2>&1 || :

%postun
update-desktop-database /usr/share/applications >/dev/null 2>&1 || :
update-mime-database /usr/share/mime >/dev/null 2>&1 || :
gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor >/dev/null 2>&1 || :
