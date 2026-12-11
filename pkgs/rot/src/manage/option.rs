//! `rot option`: any NixOS option of this host.

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;
use serde_json::Value;

use crate::install::config::nix_str;

use super::Ctx;
use super::build;
use super::nix;
use super::util::usage;

/// What `rot option` reads from the evaluation.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct OptionInfo {
    found: bool,
    /// Option names below a non-option path.
    children: Vec<String>,
    description: Option<String>,
    r#type: Option<String>,
    default: Option<String>,
    example: Option<String>,
    /// Pretty-printed value; `null` when unset, `false` when it failed.
    value: Value,
    read_only: bool,
    declarations: Vec<String>,
    definitions: Vec<String>,
    host_source: Option<String>,
}

/// Split an option name at dots; `"..."` quotes a component with dots,
/// e.g. `fileSystems."/boot".device`.
fn option_path(name: &str) -> Result<Vec<String>> {
    let bad = || {
        usage(format!(
            "invalid option name {name:?}; write it like services.openssh.enable, quoting \
             components with dots: fileSystems.\"/boot\".device"
        ))
    };
    let mut out = Vec::new();
    let mut chars = name.chars().peekable();
    loop {
        let mut part = String::new();
        if chars.peek() == Some(&'"') {
            chars.next();
            loop {
                match chars.next() {
                    None => return Err(bad()),
                    Some('"') => break,
                    Some('\\') => part.push(chars.next().ok_or_else(bad)?),
                    Some(c) => part.push(c),
                }
            }
            if !matches!(chars.peek(), None | Some('.')) {
                return Err(bad());
            }
        } else {
            while let Some(&c) = chars.peek() {
                if c == '.' {
                    break;
                }
                part.push(c);
                chars.next();
            }
        }
        if part.is_empty() || part.chars().any(char::is_control) {
            return Err(bad());
        }
        out.push(part);
        match chars.next() {
            None => return Ok(out),
            Some('.') => {}
            Some(_) => return Err(bad()),
        }
    }
}

/// The function `rot option` applies to `nixosConfigurations."<host>"`.
/// It walks `options` (descending into submodules, skipping the attribute
/// name or list index of `attrsOf`/`listOf` options), and returns plain
/// strings only, so no value needs to be serializable as JSON.
fn option_expr(path: &[String]) -> String {
    let path = path
        .iter()
        .map(|p| nix_str(p))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        r#"sys:
let
  lib = sys.lib;
  path = [ {path} ];
  base = t: if t.name == "nullOr" then base t.nestedTypes.elemType else t;
  sub = opt: names:
    let
      t = base opt.type;
      subs = opt.type.getSubOptions opt.loc;
      rest = if builtins.elem t.name [ "attrsOf" "lazyAttrsOf" "listOf" ] then builtins.tail names else names;
    in
    if builtins.attrNames subs == [ ] || rest == [ ] && names != rest then null else walk subs rest;
  walk = node: names:
    if names == [ ] then node
    else if lib.isOption node then sub node names
    else if builtins.isAttrs node && node ? ${{builtins.head names}} then walk node.${{builtins.head names}} (builtins.tail names)
    else null;
  opt = walk sys.options path;
  pretty = v: let r = builtins.tryEval (lib.generators.toPretty {{ }} v); in if r.success then r.value else "<cannot be shown>";
  literal = v: if builtins.isAttrs v && v ? _type && v ? text then v.text else pretty v;
  missing = {{ __rotMissing = true; }};
  value =
    let
      r = builtins.tryEval (
        let v = lib.attrByPath path missing sys.config; in
        if builtins.isAttrs v && v ? __rotMissing then null else lib.generators.toPretty {{ }} v
      );
    in
    if r.success then r.value else false;
  source = sys.config.rot.host.source or null;
in
if opt == null then {{ found = false; }}
else if !(lib.isOption opt) then {{ found = false; children = builtins.attrNames opt; }}
else {{
  found = true;
  description = let d = opt.description or null; in if builtins.isAttrs d then d.text or null else d;
  type = opt.type.description or opt.type.name;
  default = if opt ? defaultText then literal opt.defaultText else if opt ? default then pretty opt.default else null;
  example = if opt ? example then literal opt.example else null;
  inherit value;
  readOnly = opt.readOnly or false;
  declarations = map toString (opt.declarations or [ ]);
  definitions = map toString (opt.files or [ ]);
  hostSource = if source == null then null else toString source;
}}
"#
    )
}

/// `rot option <name>`.
pub fn option(ctx: &Ctx, name: &str) -> Result<()> {
    let path = option_path(name)?;
    let dir = ctx.flake_dir()?;
    let host = ctx.host()?;
    let flake = build::flake_ref(dir)?;
    let installable = format!("{flake}#nixosConfigurations.\"{host}\"");
    let info: OptionInfo = nix::eval_json(
        ctx,
        &installable,
        &option_expr(&path),
        &[],
        "evaluating the option",
    )
    .map_err(|e| anyhow!("{e:#}\nhint: `rot doctor` checks the configuration"))?;
    if !info.found {
        if info.children.is_empty() {
            bail!("{name} is not an option of this host");
        }
        let mut lines = vec![format!("{name} is a set of options:")];
        let shown = 60;
        for c in info.children.iter().take(shown) {
            lines.push(format!("  {name}.{c}"));
        }
        if info.children.len() > shown {
            lines.push(format!("  … and {} more", info.children.len() - shown));
        }
        println!("{}", lines.join("\n"));
        return Ok(());
    }

    let host_dir = dir.display().to_string();
    let local = |p: &str| -> String {
        match info.host_source.as_deref() {
            Some(src) if p.starts_with(src) => format!("{host_dir}{}", &p[src.len()..]),
            _ => p.to_string(),
        }
    };
    let mut lines = vec![name.to_string()];
    let field = |label: &str, text: &str, lines: &mut Vec<String>| {
        const MAX: usize = 40;
        let mut it = text.lines();
        lines.push(format!("  {label:<10}{}", it.next().unwrap_or("")));
        let rest: Vec<&str> = it.collect();
        for l in rest.iter().take(MAX) {
            lines.push(format!("  {:<10}{l}", ""));
        }
        if rest.len() > MAX {
            lines.push(format!("  {:<10}… {} more lines", "", rest.len() - MAX));
        }
    };
    if let Some(t) = &info.r#type {
        field("Type", t, &mut lines);
    }
    match &info.value {
        Value::String(v) => field("Value", v, &mut lines),
        Value::Null => field("Value", "(not set)", &mut lines),
        _ => field("Value", "(could not be evaluated)", &mut lines),
    }
    if let Some(d) = &info.default {
        field("Default", d, &mut lines);
    }
    if let Some(e) = &info.example {
        field("Example", e, &mut lines);
    }
    if info.read_only {
        field("Read-only", "yes", &mut lines);
    }
    for (label, files) in [
        ("Declared", &info.declarations),
        ("Defined", &info.definitions),
    ] {
        for (i, f) in files.iter().enumerate() {
            field(if i == 0 { label } else { "" }, &local(f), &mut lines);
        }
    }
    if let Some(d) = info
        .description
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        lines.push(String::new());
        lines.extend(d.lines().map(|l| format!("  {l}").trim_end().to_string()));
    }
    println!("{}", lines.join("\n"));
    Ok(())
}
