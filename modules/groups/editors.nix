# Application group `editors`: editors set up for this system. Each gets the
# nixd language server with the host flake's packages and options, nixfmt,
# and rot.json validation against /etc/rot/rot.schema.json. Neovim is
# configured system-wide (`vim.g.rot_lsp = false` turns it off); Helix,
# VSCodium, VS Code and Zed per user by `rot agents setup <editor>`.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib) mkOption types;

  cfg = config.rot.groups.editors;
  inherit (import ./lib.nix { inherit config lib; }) graphical;

  host = "(builtins.getFlake ${builtins.toJSON config.rot.host.flake}).nixosConfigurations.${builtins.toJSON config.rot.host.name}";
  nixd = {
    nixpkgs.expr = "${host}.pkgs";
    options.nixos.expr = "${host}.options";
    formatting.command = [ "nixfmt" ];
  };
  schemaUrl = "file:///etc/rot/rot.schema.json";
  server = {
    type = "stdio";
    command = "/run/current-system/sw/bin/rot";
    args = [ "mcp" ];
  };

  setJson = file: path: value: {
    json = { inherit file path value; };
  };

  # TOML inline values for Helix's languages.toml (strings are JSON strings,
  # which TOML accepts as basic strings).
  inlineToml =
    v:
    if builtins.isAttrs v then
      "{ ${lib.concatStringsSep ", " (lib.mapAttrsToList (k: x: "${k} = ${inlineToml x}") v)} }"
    else if builtins.isList v then
      "[ ${lib.concatMapStringsSep ", " inlineToml v} ]"
    else
      builtins.toJSON v;

  lua = v: "return ${lib.generators.toLua { } v}\n";

  vscodeSteps = program: dir: [
    {
      run = {
        argv = [
          program
          "--install-extension"
          "jnoortheen.nix-ide"
        ];
        optional = false;
      };
    }
    (setJson "@config/${dir}/settings.json" [ "nix.enableLanguageServer" ] true)
    (setJson "@config/${dir}/settings.json" [ "nix.serverPath" ] "nixd")
    (setJson "@config/${dir}/settings.json" [ "nix.serverSettings" "nixd" ] nixd)
    (setJson "@config/${dir}/mcp.json" [ "servers" "rot" ] server)
  ];

  editors = {
    neovim = {
      name = "Neovim";
      nixos.programs.neovim.enable = lib.mkDefault true;
      etc = {
        "xdg/nvim/lsp/nixd.lua".text = lua {
          cmd = [ "nixd" ];
          filetypes = [ "nix" ];
          root_markers = [
            "flake.nix"
            ".git"
          ];
          settings.nixd = nixd;
        };
        "xdg/nvim/lsp/jsonls.lua".text = lua {
          cmd = [
            "vscode-json-language-server"
            "--stdio"
          ];
          filetypes = [
            "json"
            "jsonc"
          ];
          root_markers = [ ".git" ];
          init_options.provideFormatter = true;
          settings.json = {
            validate.enable = true;
            schemas = [
              {
                fileMatch = [ "rot.json" ];
                url = schemaUrl;
              }
            ];
          };
        };
        "xdg/nvim/plugin/rot-lsp.lua".text = ''
          if vim.g.rot_lsp ~= false and vim.lsp.enable then
            vim.lsp.enable({ "nixd", "jsonls" })
          end
        '';
      };
    };
    helix = {
      name = "Helix";
      package = p: p.helix;
      steps = [
        {
          append = {
            file = "@config/helix/languages.toml";
            marker = "[language-server.nixd";
            text = ''
              # Added by `rot agents setup helix`: nixd for this Rot host.
              [language-server.nixd.config.nixd]
              ${lib.concatStringsSep "\n" (lib.mapAttrsToList (k: v: "${k} = ${inlineToml v}") nixd)}
            '';
          };
        }
      ];
    };
    vscodium = {
      name = "VSCodium";
      package = p: p.vscodium;
      graphical = true;
      steps = vscodeSteps "codium" "VSCodium/User";
    };
    vscode = {
      name = "Visual Studio Code";
      package = p: p.vscode;
      unfree = [ "vscode" ];
      graphical = true;
      steps = vscodeSteps "code" "Code/User";
    };
    zed = {
      name = "Zed";
      package = p: p.zed-editor;
      graphical = true;
      steps = [
        (setJson "@config/zed/settings.json" [ "auto_install_extensions" "nix" ] true)
        (setJson "@config/zed/settings.json"
          [ "languages" "Nix" "language_servers" ]
          [
            "nixd"
            "!nil"
            "..."
          ]
        )
        (setJson "@config/zed/settings.json" [ "lsp" "nixd" "settings" ] nixd)
        (setJson "@config/zed/settings.json" [ "context_servers" "rot" ] {
          inherit (server) command args;
        })
      ];
    };
  };

  programs = import ./programs.nix {
    inherit lib pkgs graphical;
    group = "editors";
    table = editors;
    chosen = cfg.programs;
  };
in
{
  options.rot.groups.editors.programs = mkOption {
    type = types.listOf (types.enum (builtins.attrNames editors));
    default = [
      "neovim"
      "helix"
    ]
    ++ lib.optional graphical "vscodium";
    defaultText = lib.literalExpression ''[ "neovim" "helix" ] ++ lib.optional graphicalDesktop "vscodium"'';
    example = [
      "neovim"
      "zed"
    ];
    description = ''
      Editors installed by the `editors` group:
      ${
        lib.concatStringsSep ", " (
          lib.mapAttrsToList (
            id: e: "`${id}` (${e.name}${lib.optionalString (e ? unfree) ", unfree"})"
          ) editors
        )
      }.
      Each is set up with nixd for the host flake (completion of every
      option, `rot.*` included) and with the JSON Schema of rot.json; see
      docs/editors.md.
    '';
  };

  config = lib.mkIf cfg.enable (
    lib.mkMerge [
      programs.config
      {
        environment.systemPackages = [
          pkgs.nixd
          pkgs.nixfmt
          pkgs.vscode-json-languageserver
        ];
      }
    ]
  );
}
