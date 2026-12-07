let
  current = builtins.getFlake "path:${toString ../..}";
  baseline = builtins.getFlake "github:zhaofengli/attic/7a19204df10d606c5070e6bb72615c3461900c05";
  system = builtins.currentSystem;
  pkgs = current.inputs.nixpkgs.legacyPackages.${system};
  before = baseline.packages.${system}.attic-server;
  after = current.packages.${system}.attic-server.overrideAttrs (_: {
    doCheck = true;
  });
in
pkgs.writeShellApplication {
  name = "attic-metadata-benchmark";
  runtimeInputs = [ pkgs.python3 pkgs.postgresql ];
  text = ''
    exec python3 ${./metadata.py} \
      --before ${before}/bin/atticd \
      --after ${after}/bin/atticd
  '';
}
