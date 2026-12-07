{
  description = "Aleph-Margin: Cross-Silicon Real-Time Timing Drift & Fault Detector for Elodin Aleph";

  nixConfig = {
    extra-substituters = ["https://s3-us-west-2.amazonaws.com/elodin-nix-cache"];
    extra-trusted-public-keys = [
      "elodin-cache-1:vvbmIQvTOjcBjIs8Ri7xlT2I3XAmeJyF5mNlWB+fIwM="
    ];
    fallback = true;
  };

  inputs = {
    aleph.url = "github:elodin-sys/elodin/main?dir=aleph";
    nixpkgs.follows = "aleph/nixpkgs";
  };

  outputs = {
    nixpkgs,
    aleph,
    self,
    ...
  }: rec {
    system = "aarch64-linux";
    pkgs = import nixpkgs {
      inherit system;
      overlays = [
        aleph.overlays.jetpack
        aleph.overlays.default
      ];
    };

    alephMarginGuardPkg = pkgs.rustPlatform.buildRustPackage {
      pname = "aleph-margin-guard";
      version = "0.1.0";
      src = ./.;
      cargoLock.lockFile = ./Cargo.lock;
      cargoBuildFlags = ["-p" "aleph-margin-guard"];
      doCheck = true;
      cargoTestFlags = ["-p" "margin-core"];
    };

    nixosModules.margin-guard = {
      config,
      lib,
      pkgs,
      ...
    }:
      import ./modules/margin-guard.nix {
        inherit config lib pkgs alephMarginGuardPkg;
      };

    nixosModules.default = {config, ...}: {
      imports =
        (with aleph.nixosModules; [
          "${nixpkgs}/nixos/modules/profiles/minimal.nix"
          jetpack
          hardware
          fs
          usb-eth
          wifi
          minimal
          elodin
          elodin-db
          aleph-serial-bridge
          tegrastats-bridge
          aleph-setup
          aleph-base
          aleph-dev
          stm
          mekf
        ])
        ++ [nixosModules.margin-guard];

      nixpkgs.overlays = [
        aleph.overlays.jetpack
        aleph.overlays.default
      ];

      system.stateVersion = "25.11";
      i18n.supportedLocales = [(config.i18n.defaultLocale + "/UTF-8")];

      services.openssh.enable = true;
      services.openssh.settings = {
        PasswordAuthentication = true;
        PermitRootLogin = "yes";
      };
      security.sudo.wheelNeedsPassword = false;
      nix.settings.trusted-users = ["@wheel"];

      services.aleph-margin-guard = {
        enable = true;
        dbAddr = "127.0.0.1:2240";
        sampleHz = 800;
        arlThresholdB = 120;
      };
    };

    nixosConfigurations = {
      default = nixpkgs.lib.nixosSystem {
        inherit system;
        modules = [nixosModules.default];
      };
    };

    packages.aarch64-linux = {
      aleph-margin-guard = alephMarginGuardPkg;
      sdimage = aleph.packages.aarch64-linux.sdimage;
      default = nixosConfigurations.default.config.system.build.toplevel;
    };
  };
}
