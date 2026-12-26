{
  description = "flowmap: dev shell (the crate is consumed as a git dependency, not packaged here)";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  # The toolchain comes from nixpkgs, pinned by flake.lock, so a Nix GC can't break it the way it
  # can a rustup install (rustup patches its binaries to a glibc store path that nothing roots).
  outputs = { self, nixpkgs }:
    let
      pkgs = nixpkgs.legacyPackages.x86_64-linux;
    in
    {
      devShells.x86_64-linux.default = pkgs.mkShell {
        packages = with pkgs; [ cargo rustc clippy rustfmt rust-analyzer ];
        RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
      };
    };
}
