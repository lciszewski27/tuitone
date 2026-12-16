# Legacy entry point for non-flake Nix users:
#
#   nix-build            # -> ./result/bin/tuitone
#   nix-env -i -f default.nix
#
# Flake users should prefer flake.nix (`nix build`, `nix run .`,
# `nix profile install github:lciszewski27/tuitone`).
{ pkgs ? import <nixpkgs> { } }:

let
  # Same single source of truth as flake.nix: the version follows
  # Cargo.toml, which is bumped at release time.
  version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).package.version;
in
pkgs.callPackage ./nix/tuitone.nix { inherit version; }
