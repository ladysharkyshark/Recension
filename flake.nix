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
        ];

        # GPUI links to these.
        buildInputs = [
          pkgs.fontconfig
          pkgs.libxcb
          pkgs.libxkbcommon
        ];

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
