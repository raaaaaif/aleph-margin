{
  config,
  lib,
  pkgs,
  alephMarginGuardPkg,
  ...
}: let
  cfg = config.services.aleph-margin-guard;
in {
  options.services.aleph-margin-guard = {
    enable = lib.mkEnableOption "Aleph-Margin real-time timing drift and actuator fault guard";
    dbAddr = lib.mkOption {
      type = lib.types.str;
      default = "127.0.0.1:2240";
      description = "elodin-db TCP address to monitor.";
    };
    sampleHz = lib.mkOption {
      type = lib.types.int;
      default = 800;
      description = "Nominal Aleph IMU/MEKF monitoring frequency in Hz.";
    };
    arlThresholdB = lib.mkOption {
      type = lib.types.int;
      default = 120;
      description = "Ramdas Universal E-Detector nonasymptotic ARL threshold b.";
    };
  };

  config = lib.mkIf cfg.enable {
    systemd.services.margin-guard = {
      description = "Aleph-Margin real-time timing drift and actuator fault monitor";
      wantedBy = ["multi-user.target"];
      after = ["elodin-db.service" "mekf.service"];
      wants = ["elodin-db.service"];
      serviceConfig = {
        Type = "exec";
        User = "root";
        ExecStart = "${alephMarginGuardPkg}/bin/aleph-margin-guard --db-addr ${cfg.dbAddr} --hz ${toString cfg.sampleHz} --arl-b ${toString cfg.arlThresholdB}";
        KillSignal = "SIGINT";
        Restart = "on-failure";
        RestartSec = "1s";
        Environment = "RUST_LOG=info";
        CPUSchedulingPolicy = "fifo";
        CPUSchedulingPriority = 80;
        MemoryDenyWriteExecute = true;
      };
    };
  };
}
