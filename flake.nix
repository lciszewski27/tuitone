{
  description = "tuitone — fast music TUI (YouTube Music by default, .arch QuickJS modules supported)";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs =
    { self, nixpkgs }:
    let
      # Single source of truth for the package version: Cargo.toml is
      # bumped at release time (see README "Release flow"), so both the
      # flake package and default.nix derive the version from it instead
      # of duplicating a literal here that could drift.
      version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).package.version;

      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = nixpkgs.lib.genAttrs systems;
    in
    {
      packages = forAllSystems (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          tuitone = pkgs.callPackage ./nix/tuitone.nix { inherit version; };
          default = self.packages.${system}.tuitone;
        }
      );

      apps = forAllSystems (
        system:
        let
          tuitone = self.packages.${system}.tuitone;
        in
        {
          default = {
            type = "app";
            program = "${tuitone}/bin/tuitone";
          };
        }
      );

      # For consumers who would rather add tuitone to their own package
      # set (e.g. Home Manager / another flake's pkgs):
      #   overlays = [ inputs.tuitone.overlays.default ];
      #   pkgs.tuitone
      overlays.default = final: _prev: {
        tuitone = final.callPackage ./nix/tuitone.nix { inherit version; };
      };

      devShells = forAllSystems (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          default = pkgs.mkShell {
            packages = [
              pkgs.cargo
              pkgs.rustc
              pkgs.rustfmt
              pkgs.clippy
              pkgs.pkg-config
              pkgs.mpv
              pkgs.ffmpeg
              pkgs.yt-dlp
            ];
            # Trailing colon: keep the normal PATH after the shell's.
            shellHook = ''
              export PATH="$PWD/target/debug:$PATH"
            '';
          };
        }
      );

      formatter = forAllSystems (system: nixpkgs.legacyPackages.${system}.nixfmt);
    };
}
