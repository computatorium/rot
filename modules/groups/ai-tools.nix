# Application group `ai-tools`: AI coding agents ("harnesses") that know how
# to manage this system through Rot's MCP server (`rot mcp`) and the `rot`
# Agent Skill (/etc/rot/agents/skills/rot); docs/agents.md.
#
# rot.groups.ai-tools.programs chooses the harnesses. Each is one entry of
# `harnesses` below (fields in ./programs.nix): its Nixpkgs package, the
# unfree package names allowed for it (through the additive
# nixpkgs.config.allowUnfreePackages; nothing else unfree is allowed), its
# system-wide files and the per-user steps of `rot agents setup`.
# System-wide files are used where the harness documents a system location:
#
#   codex      /etc/codex/config.toml (the lowest configuration layer) and
#              /etc/codex/skills (admin skills)
#   opencode   /etc/opencode/opencode.json and /etc/opencode/skills; this
#              layer wins over the user's, so it holds the rot server entry
#              only (users can still set `disabled` on it)
#   gemini-cli /etc/gemini-cli/system-defaults.json (the lowest layer)
#   crush      /etc/crush/crush.json (the lowest layer)
#
# The others read only their user configuration, where `rot agents setup`
# adds the server (or runs the harness's own `mcp add`). The skill is linked
# into ~/.agents/skills, read by Gemini CLI, pi, oh-my-pi, Crush, Amp and
# Codex, or ~/.claude/skills for Claude Code. goose (YAML configuration)
# and aider (no MCP) are installed without Rot configuration.
#
# Gemini CLI is marked for removal in Nixpkgs (replaced by Antigravity CLI)
# and is not a default. Not offered: qwen-code (Darwin only in Nixpkgs
# 26.11). Programs that are not available for this platform are skipped
# with a warning.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib) mkOption types;

  cfg = config.rot.groups.ai-tools;
  enabled = cfg.enable;
  graphical = (import ../../catalog.nix).desktops.${config.rot.desktop}.preset != "console";

  command = [
    "/run/current-system/sw/bin/rot"
    "mcp"
  ];
  server = {
    command = lib.head command;
    args = lib.tail command;
  };
  skill = ../../skills/rot;
  linkSkill = path: {
    link = {
      inherit path;
      target = "/etc/rot/agents/skills/rot";
    };
  };
  agentsSkill = linkSkill "~/.agents/skills/rot";
  setJson = file: path: value: {
    json = { inherit file path value; };
  };
  cursorMcp = setJson "~/.cursor/mcp.json" [ "mcpServers" "rot" ] server;
  run = optional: argv: {
    run = { inherit argv optional; };
  };
  toml = (pkgs.formats.toml { }).generate;

  harnesses = {
    claude-code = {
      name = "Claude Code";
      package = p: p.claude-code;
      unfree = [ "claude-code" ];
      steps = [
        (run true [
          "claude"
          "mcp"
          "remove"
          "--scope"
          "user"
          "rot"
        ])
        (run false (
          [
            "claude"
            "mcp"
            "add"
            "--scope"
            "user"
            "rot"
            "--"
          ]
          ++ command
        ))
        (linkSkill "~/.claude/skills/rot")
      ];
    };
    codex = {
      name = "Codex";
      package = p: p.codex;
      etc = {
        "codex/config.toml".source = toml "codex-config.toml" { mcp_servers.rot = server; };
        "codex/skills/rot".source = skill;
      };
    };
    opencode = {
      name = "opencode";
      package = p: p.opencode;
      etc = {
        "opencode/opencode.json".text = builtins.toJSON {
          mcp.servers.rot = {
            type = "local";
            inherit command;
          };
        };
        "opencode/skills/rot".source = skill;
      };
    };
    gemini-cli = {
      name = "Gemini CLI";
      package = p: p.gemini-cli;
      etc."gemini-cli/system-defaults.json".text = builtins.toJSON { mcpServers.rot = server; };
      steps = [ agentsSkill ];
    };
    antigravity = {
      name = "Antigravity CLI";
      package = p: p.antigravity-cli;
      unfree = [ "antigravity-cli" ];
      steps = [ (setJson "~/.gemini/config/mcp_config.json" [ "mcpServers" "rot" ] server) ];
    };
    pi = {
      name = "pi";
      package = p: p.pi-coding-agent;
      steps = [
        (setJson "~/.pi/agent/mcp.json" [ "mcpServers" "rot" ] server)
        agentsSkill
      ];
    };
    omp = {
      name = "oh-my-pi";
      package = p: p.omp;
      steps = [
        (setJson "~/.omp/agent/mcp.json" [ "mcpServers" "rot" ] server)
        agentsSkill
      ];
    };
    crush = {
      name = "Crush";
      package = p: p.crush;
      unfree = [ "crush" ];
      etc."crush/crush.json".text = builtins.toJSON {
        mcp.rot = {
          type = "stdio";
        }
        // server;
      };
      steps = [ agentsSkill ];
    };
    amp = {
      name = "Amp";
      package = p: p.amp-cli;
      unfree = [ "amp-cli" ];
      steps = [
        (setJson "@config/amp/settings.json" [ "amp.mcpServers" "rot" ] server)
        agentsSkill
      ];
    };
    copilot = {
      name = "GitHub Copilot CLI";
      package = p: p.github-copilot-cli;
      unfree = [ "github-copilot-cli" ];
      steps = [
        (setJson "~/.copilot/mcp-config.json" [ "mcpServers" "rot" ] (
          {
            type = "local";
            tools = [ "*" ];
          }
          // server
        ))
      ];
    };
    cursor-agent = {
      name = "Cursor CLI";
      package = p: p.cursor-cli;
      unfree = [ "cursor-cli" ];
      steps = [ cursorMcp ];
    };
    cursor = {
      name = "Cursor";
      package = p: p.code-cursor;
      unfree = [ "cursor" ];
      graphical = true;
      steps = [ cursorMcp ];
    };
    goose = {
      name = "goose";
      package = p: p.goose-cli;
    };
    aider = {
      name = "aider";
      package = p: p.aider-chat;
    };
  };

  programs = import ./programs.nix {
    inherit lib pkgs graphical;
    group = "ai-tools";
    table = harnesses;
    chosen = cfg.programs;
  };
in
{
  options.rot.groups.ai-tools.programs = mkOption {
    type = types.listOf (types.enum (builtins.attrNames harnesses));
    default = [
      "claude-code"
      "codex"
      "opencode"
      "pi"
      "omp"
    ];
    example = [
      "codex"
      "opencode"
      "cursor"
    ];
    description = ''
      AI harnesses installed by the `ai-tools` group:
      ${
        lib.concatStringsSep ", " (
          lib.mapAttrsToList (
            id: h: "`${id}` (${h.name}${lib.optionalString (h ? unfree) ", unfree"})"
          ) harnesses
        )
      }.
      Unfree ones are allowed by name only. Each gets Rot's MCP server and
      skill, system-wide where the harness reads a system configuration,
      otherwise with `rot agents setup` (once per user).
    '';
  };

  config = lib.mkIf enabled programs.config;
}
