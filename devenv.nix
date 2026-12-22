{
  pkgs,
  lib,
  ...
}: let
  runtimeLibs = with pkgs; [
    wayland
    libxkbcommon
    vulkan-loader
    libGL
    dbus
    fontconfig
    xorg.libX11
    xorg.libXcursor
    xorg.libXi
    xorg.libXrandr
  ];
in {
  languages = {
    rust.enable = true;
    python.enable = true;
  };

  packages = with pkgs;
    [
      pkg-config
      git
    ]
    ++ runtimeLibs;

  env.LD_LIBRARY_PATH = lib.makeLibraryPath runtimeLibs;
}
