{
  lib,
  rustPlatform,
  pkg-config,
  makeWrapper,
  openssl,
  zstd,
  mpv,
  ffmpeg,
  yt-dlp,
  version,
}:

rustPlatform.buildRustPackage (finalAttrs: {
  pname = "tuitone";
  inherit version;

  # The flake (and default.nix) source this tree as-is; cleanSource keeps
  # plain `nix-build` from a dirty checkout from copying .git/ and the
  # local target/ directory into the store.
  src = lib.cleanSourceWith {
    src = ./..;
    filter =
      name: _type:
      let
        base = baseNameOf name;
      in
      base != ".git" && base != "target" && base != "result";
  };

  cargoLock.lockFile = ../Cargo.lock;

  nativeBuildInputs = [
    pkg-config
    makeWrapper
  ];

  # tuitone embeds libmpv in-process. libmpv2-sys only emits
  # `rustc-link-lib=mpv` (pregenerated bindings, no pkg-config probe),
  # so the linker search path has to come from stdenv's buildInputs
  # handling — the cc wrapper adds `-L <mpv>/lib` for us and the fixup
  # phase stamps the matching RUNPATH into the binary.
  #
  # openssl and zstd are transitive build-time needs (native-tls ->
  # openssl -> openssl-sys and zstd-sys both probe pkg-config); without
  # them the build only works on machines that happen to have the
  # libraries/headers in /usr.
  buildInputs = [
    mpv
    openssl
    zstd
  ];

  postInstall = ''
    install -Dm644 packaging/tuitone.desktop \
      $out/share/applications/tuitone.desktop
    install -Dm644 packaging/tuitone.svg \
      $out/share/icons/hicolor/scalable/apps/tuitone.svg
    install -Dm644 LICENSE $out/share/doc/tuitone/LICENSE
    install -Dm644 CHANGELOG.md $out/share/doc/tuitone/CHANGELOG.md
    install -Dm644 config.example.toml $out/share/doc/tuitone/config.example.toml

    # ffmpeg (spectrum decode for DASH/HLS module streams) and yt-dlp
    # (last-resort stream fallback) are invoked by bare name and can be
    # overridden in config.toml ([spectrum] ffmpeg_binary,
    # [ytmusic] ytdlp_binary); put the packaged ones on PATH so a Nix
    # install works without a system profile providing them.
    wrapProgram $out/bin/tuitone \
      --prefix PATH : ${lib.makeBinPath [ ffmpeg yt-dlp ]}
  '';

  meta = {
    description = "Fast music TUI — YouTube Music by default, .arch (QuickJS) modules supported";
    homepage = "https://github.com/lciszewski27/tuitone";
    changelog = "https://github.com/lciszewski27/tuitone/blob/v${finalAttrs.version}/CHANGELOG.md";
    license = lib.licenses.mit;
    mainProgram = "tuitone";
    platforms = lib.platforms.linux;
  };
})
