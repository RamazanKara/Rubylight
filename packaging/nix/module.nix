# services.rubylight on NixOS. The options follow services.sunshine's in nixpkgs.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.rubylight;
  inherit (lib) mkOption mkEnableOption mkIf types;
  # Follow the single native-ports gate in client/protocol/core/src/native_ports.rs.
  nativePortsFile = ../../client/protocol/core/src/native_ports.rs;
  nativePortsEnabled =
    builtins.pathExists nativePortsFile
    && builtins.match ".*pub const ENABLED: bool = true;.*" (builtins.readFile nativePortsFile) != null;
in
{
  options.services.rubylight = {
    enable = mkEnableOption "Rubylight, a game streaming host for Nightjar, Moonlight and web browsers";
    package = mkOption {
      type = types.package;
      default = pkgs.callPackage ./package.nix { };
      defaultText = lib.literalExpression "pkgs.callPackage ./package.nix { }";
      description = "The Rubylight package to use.";
    };
    autoStart = mkOption {
      type = types.bool;
      default = true;
      description = "Whether the host starts with the desktop of a user who signs in.";
    };
    openFirewall = mkOption {
      type = types.bool;
      default = false;
      description = ''
        Whether to open the ports devices stream over. The console's port stays closed.
        These are the default ports: open your own if you change the port in the console.
      '';
    };
    beforeSignIn = mkOption {
      type = types.listOf types.str;
      default = [ ];
      example = [ "player" ];
      description = ''
        Users whose host runs from the start of the PC, without anybody signing in. It streams private
        Gamescope games. These users' services start with the PC, and every program of theirs can
        type and click in the session of whoever sits at the PC. Name only users you trust.
      '';
    };
    virtualDisplays = mkEnableOption "the kernel module for virtual displays, for a PC without a screen";
  };

  config = mkIf cfg.enable (
    lib.mkMerge [
      {
        environment.systemPackages = [ cfg.package ];
        # The units, with ExecStart in the store.
        systemd.packages = [ cfg.package ];
        systemd.user.services.rubylight = {
          wantedBy = mkIf cfg.autoStart [ "graphical-session.target" ];
          # Games and launchers come from the user's own PATH.
          environment.PATH = lib.mkForce null;
        };

        boot.kernelModules = [
          "uinput"
          "uhid"
        ];
        services.udev.packages = [ cfg.package ];
        users.groups.rubylight-input = { };
        services.pipewire = {
          enable = lib.mkDefault true;
          pulse.enable = lib.mkDefault true;
        };
        security.rtkit.enable = lib.mkDefault true;
        hardware.graphics.enable = lib.mkDefault true;

        networking.firewall = mkIf cfg.openFirewall {
          allowedTCPPorts = [
            47984
            47989
            48010
          ];
          allowedUDPPorts = lib.optionals nativePortsEnabled [ 47984 ];
          allowedUDPPortRanges = [
            {
              from = 47998;
              to = 48000;
            }
          ];
        };
      }
      (mkIf (cfg.beforeSignIn != [ ]) {
        users.users = lib.genAttrs cfg.beforeSignIn (_: {
          linger = true;
          extraGroups = [ "rubylight-input" ];
        });
        systemd.user.targets.rubylight-boot = {
          wantedBy = [ "default.target" ];
          unitConfig.ConditionUser = map (name: "|${name}") cfg.beforeSignIn;
        };
      })
      (mkIf cfg.virtualDisplays (
        let
          module = config.boot.kernelPackages.callPackage ./vdisplay.nix { };
        in
        {
          boot.extraModulePackages = [ module ];
          boot.kernelModules = [ "rubylight_vdisplay" ];
          services.udev.packages = [ module ];
          users.groups.rubylight = { };
        }
      ))
    ]
  );
}
