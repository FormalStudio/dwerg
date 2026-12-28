{ config, lib, pkgs, ... }:
let
  cfg = config.programs.dwerg;
  toml = pkgs.formats.toml { };
in {
  options.programs.dwerg = {
    enable = lib.mkEnableOption "Dwerg desktop preferences";
    package = lib.mkOption {
      type = lib.types.nullOr lib.types.package;
      default = null;
      description = "Dwerg package to install in the user profile. Leave null for a system installation.";
    };
    settings = lib.mkOption {
      type = toml.type;
      default = { };
      example = lib.literalExpression ''
        {
          workspaces.names = [ "Web" "Terminal" "Code" ];
          keys.focus-right = [ "Super+Right" "Super+l" ];
          keys.lock = [ "Super+Ctrl+l" ];
          windows.rule = [ { app = "firefox"; workspace = 1; } ];
        }
      '';
      description = "Dwerg defaults. Local changes in Settings override these values.";
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [ {
      assertion = pkgs.stdenv.hostPlatform.isLinux;
      message = "Dwerg requires Linux.";
    } ];
    home.packages = lib.optional (cfg.package != null) cfg.package;
    xdg.configFile."dwerg/home-manager.toml".source = toml.generate "dwerg-home-manager.toml" cfg.settings;
  };
}
