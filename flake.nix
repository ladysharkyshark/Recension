{
  description = "Recension, a music library manager: development shell";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { nixpkgs, rust-overlay, ... }:
    let
      system = "x86_64-linux";

      pkgs = import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
        # Everything unfree in the shell, by name. Anything else is refused.
        config.allowUnfreePredicate = pkg: builtins.elem (nixpkgs.lib.getName pkg) [
          "claude-code"
        ];
      };

      rust = pkgs.rust-bin.stable.latest.default.override {
        extensions = [ "rust-src" "rust-analyzer" ];
        # Checks that sincope builds without an operating system.
        targets = [ "thumbv7em-none-eabihf" ];
      };
    in
    {
      devShells.${system}.default = pkgs.mkShell {
        packages = [
          pkgs.claude-code
          rust
          pkgs.jq # For compare-benchmarks.sh.
          pkgs.pkg-config
          pkgs.cmake # Builds libFLAC, libaom and libavif.
          pkgs.nasm # Both for libaom.
          pkgs.perl
          pkgs.rustPlatform.bindgenHook # Finds libclang, for libopusenc's bindings.
        ];

        buildInputs = [
          # GPUI links to these.
          pkgs.fontconfig
          pkgs.libxcb
          pkgs.libxkbcommon
          # The codec crate links to this.
          pkgs.libopus
          pkgs.libopusenc
        ];

        # opusenc-sys looks for libopus's headers here, but only asks for libopusenc's.
        NIX_CFLAGS_COMPILE = "-I${pkgs.libopus.dev}/include/opus";

        # GPUI loads these while it runs, so the linker does not record where they are.
        LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath [
          pkgs.vulkan-loader
          pkgs.wayland
        ];
        # Nix programs only find graphics drivers by themselves on NixOS, so point to Mesa's.
        VK_ADD_DRIVER_FILES = "${pkgs.mesa}/share/vulkan/icd.d";
      };
    };
}
