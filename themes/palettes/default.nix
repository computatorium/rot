# Palettes and accents: data, validation and the palette -> role mapping.
# Pure (needs only lib), so packages and modules share it without a package
# set.
#
#   pal = import ./themes/palettes { inherit lib; };
#
#   pal.palettes.<id>.variants.{dark,light}   one entry per variant:
#     { id; scheme; name; author; source; variant; license; colors; roles; }
#   pal.accents.<id>                          { id; name; color; }
#   pal.fonts.<id>                            ../fonts.nix entries with `id`
#   pal.problems { theme; palette; accent; mode; fonts ? { }; }
#     => [ "message" ... ]; empty when the choice is valid
#   pal.resolve { theme; palette; accent; mode; fonts ? { }; pixelScale ? 1; }
#     => the look every theme consumer renders (throws the first problem):
#        { theme; palette; accent; mode; native; modes; entry = mode: ...;
#          fonts = { font monoFont serifFont emojiFont fontSize ids packages };
#          pixelScale;
#          roles = mode: { background text ... accent accentText ... font ... };
#          ansi = mode: [ 16 colours ]; gnomeAccent = mode: "blue" ...; }
#   pal.json                                  /etc/rot/palettes.json
#
# `fonts` is rot.appearance.fonts ({ ui monospace serif emoji size }, ids
# of ../fonts.nix; missing keys take its defaults). `pixelScale` is the
# device-pixel factor of X11 sessions (bars sized in pixels), 1 elsewhere.
#
# Sources: assets/palette.nix (Rot's own palettes) and schemes.json, generated
# from tinted-theming/schemes by update.sh (MIT, LICENSE.tinted-theming).
{ lib }:
let
  inherit (lib)
    concatStringsSep
    filter
    head
    ;

  colors = import ../colors.nix { inherit lib; };
  rotData = import ../../assets/palette.nix;
  schemeData = import ./schemes.nix;
  accentData = import ./accents.nix;
  fontData = import ../fonts.nix;

  modeNames = [
    "dark"
    "light"
  ];
  baseKeys = map (d: "base0${d}") (lib.stringToCharacters "0123456789ABCDEF");
  brightKeys = map (d: "base1${d}") (lib.stringToCharacters "01234567");
  roleKeys = [
    "background"
    "text"
    "surface"
    "muted"
    "unfocused"
    "separator"
    "selection"
    "selectionText"
    "urgent"
    "urgentText"
    "warning"
    "warningText"
    "success"
    "successText"
    "accent"
  ];
  fontCategories = [
    "ui"
    "monospace"
    "serif"
    "emoji"
  ];
  fontKeys = {
    ui = "font";
    monospace = "monoFont";
    serif = "serifFont";
    emoji = "emojiFont";
  };
  fontSizes = fontData.sizes;
  fonts = lib.mapAttrs (id: f: f // { inherit id; }) fontData.fonts;

  pick = keys: attrs: lib.getAttrs (filter (k: attrs ? ${k}) keys) attrs;

  rotEntries = lib.concatLists (
    lib.mapAttrsToList (
      id: p:
      map (
        variant:
        let
          v = p.${variant};
        in
        {
          inherit id variant;
          scheme = id;
          name = "${p.name} ${if variant == "dark" then "Dark" else "Light"}";
          author = "Rot";
          source = "rot";
          license = "CC-BY-SA-4.0";
          colors = pick (baseKeys ++ brightKeys) v;
          roles = pick roleKeys v;
          console = v.console or null;
        }
      ) (filter (m: p ? ${m}) modeNames)
    ) rotData
  );

  schemeEntries = map (
    s:
    s
    // {
      roles = { };
      console = null;
    }
  ) schemeData.palettes;

  entries = rotEntries ++ schemeEntries;

  palettes = lib.mapAttrs (id: es: {
    inherit id;
    inherit (head es) source;
    variants = builtins.listToAttrs (map (e: lib.nameValuePair e.variant e) es);
  }) (builtins.groupBy (e: e.id) entries);

  schemes = builtins.listToAttrs (map (e: lib.nameValuePair e.scheme e) entries);

  accents = lib.mapAttrs (id: a: a // { inherit id; }) accentData;

  # Colour choice -------------------------------------------------------------

  readableOn =
    bg: candidates: fallback:
    let
      ok = filter (c: colors.contrast c bg >= 4.5) candidates;
      all = candidates ++ fallback;
      best = lib.foldl' (
        a: b: if colors.contrast b bg > colors.contrast a bg then b else a
      ) (head all) all;
    in
    if ok != [ ] then head ok else best;

  # Roles of a base16 palette, after the tinted-theming styling guide.
  derived =
    c:
    let
      background = c.base00;
      text = c.base05;
      selection = c.base02;
      on = color: readableOn color [ background text ] [ "#000000" "#ffffff" ];
    in
    {
      inherit background text selection;
      surface = c.base01;
      separator = c.base02;
      unfocused = c.base03;
      muted =
        readableOn background
          [
            c.base04
            (colors.mix c.base04 text 0.5)
          ]
          [ text ];
      selectionText = readableOn selection [ text c.base07 background ] [ "#000000" "#ffffff" ];
      urgent = c.base08;
      urgentText = on c.base08;
      warning = c.base0A;
      warningText = on c.base0A;
      success = c.base0B;
      successText = on c.base0B;
      accent = c.base0D;
    };

  ansiOf =
    c:
    let
      bright = k: fallback: c.${k} or c.${fallback};
    in
    [
      c.base00
      c.base08
      c.base0B
      c.base0A
      c.base0D
      c.base0E
      c.base0C
      c.base05
      c.base03
      (bright "base12" "base08")
      (bright "base14" "base0B")
      (bright "base13" "base0A")
      (bright "base16" "base0D")
      (bright "base17" "base0E")
      (bright "base15" "base0C")
      c.base07
    ];

  # Accent -> the libadwaita accent-color name: the named accent itself, else
  # slate for grays and the nearest hue of the others.
  gnomeAccentOf =
    color:
    let
      hsl = colors.hsl color;
      chromatic = lib.filterAttrs (id: _: id != "slate") accents;
      distance =
        a:
        let
          d = lib.mod (builtins.floor (hsl.h - colors.hue a.color + 540)) 360 - 180;
        in
        if d < 0 then -d else d;
      nearest = lib.foldl' (a: b: if distance b < distance a then b else a) accents.blue (
        builtins.attrValues chromatic
      );
    in
    if hsl.s < 0.25 || hsl.l < 0.12 || hsl.l > 0.92 then "slate" else nearest.id;

  parseAccent =
    a:
    if a == "palette" then
      { kind = "palette"; }
    else if accents ? ${a} then
      {
        kind = "named";
        inherit (accents.${a}) color;
        gnome = a;
      }
    else if colors.normalize a != null then
      {
        kind = "hex";
        color = colors.normalize a;
      }
    else
      null;

  # rot.appearance.fonts -> family names, size and packages.
  resolveFonts =
    f:
    let
      ids = fontData.defaults // lib.filterAttrs (k: v: builtins.elem k fontCategories && v != null) f;
      size = if f.size or null == null then fontSizes.default else f.size;
    in
    lib.mapAttrs' (cat: key: lib.nameValuePair key fonts.${ids.${cat}}.family) fontKeys
    // {
      fontSize = size;
      inherit ids;
      packages = lib.unique (map (cat: fonts.${ids.${cat}}.package) fontCategories);
    };

  roles =
    entry: accent: fontRoles:
    let
      own = derived entry.colors // entry.roles;
      spec = parseAccent accent;
      explicit = spec.kind != "palette";
      color = if explicit then spec.color else own.accent;
      on = c: readableOn c [ own.background own.text ] [ "#000000" "#ffffff" ];
      accentText = on color;
    in
    own
    // fontRoles
    // {
      accent = color;
      focused = color;
      inherit accentText;
      # The accent as text or line on the background, made readable.
      accentFg =
        readableOn own.background
          [
            color
            (colors.mix color own.text 0.35)
            (colors.mix color own.text 0.7)
          ]
          [ own.text ];
    }
    // lib.optionalAttrs explicit {
      selection = color;
      selectionText = accentText;
    };

  # Validation ----------------------------------------------------------------

  chars = lib.stringToCharacters;

  # Levenshtein distance, for suggestions only.
  distance =
    a: b:
    let
      bs = chars b;
      step =
        prev: ca:
        let
          go =
            row: i: bsLeft: diag:
            if bsLeft == [ ] then
              row
            else
              let
                above = builtins.elemAt prev (i + 1);
                left = lib.last row;
                cost = if ca == head bsLeft then 0 else 1;
                v = lib.min (lib.min (above + 1) (left + 1)) (diag + cost);
              in
              go (row ++ [ v ]) (i + 1) (builtins.tail bsLeft) above;
        in
        go [ (head prev + 1) ] 0 bs (head prev);
    in
    lib.last (lib.foldl' step (lib.range 0 (builtins.length bs)) (chars a));

  suggest =
    candidates: wanted:
    let
      w = lib.toLower wanted;
      scored = map (id: {
        inherit id;
        d =
          if lib.hasInfix w id || (builtins.stringLength id >= 4 && lib.hasInfix id w) then
            0
          else
            distance w id;
      }) candidates;
      close = filter (s: s.d <= 3) scored;
      sorted = lib.sort (a: b: a.d < b.d || (a.d == b.d && a.id < b.id)) close;
    in
    map (s: s.id) (lib.take 6 sorted);

  quoted = l: concatStringsSep ", " (map builtins.toJSON l);

  variantsOf = id: filter (m: palettes.${id}.variants ? ${m}) modeNames;

  fontEntries = fonts;

  problems =
    {
      theme,
      palette,
      accent,
      mode,
      fonts ? { },
      ...
    }:
    let
      known = palettes ? ${palette};
      alias = schemes.${palette} or null;
      close = suggest (builtins.attrNames palettes) palette;
      paletteProblem =
        if known then
          [ ]
        else if alias != null then
          [
            ''rot.appearance.palette = "${palette}" is the ${alias.variant} variant of palette "${alias.id}": set rot.appearance.palette = "${alias.id}" and rot.appearance.mode = "${alias.variant}".''
          ]
        else
          [
            "rot.appearance.palette = ${builtins.toJSON palette} is not a known palette${
              if close == [ ] then "" else " (close matches: ${quoted close})"
            }. `rot theme list` shows every palette."
          ];
      accentProblem =
        if parseAccent accent != null then
          [ ]
        else
          let
            close = suggest (builtins.attrNames accents) accent;
          in
          [
            ''rot.appearance.accent = ${builtins.toJSON accent} is neither "palette", a named accent (${quoted (builtins.attrNames accents)}) nor a "#rrggbb" colour${
              if close == [ ] then "" else " (did you mean ${quoted close}?)"
            }.''
          ];
      modeProblem =
        if theme == "native" || !known || builtins.elem mode (variantsOf palette) then
          [ ]
        else
          let
            v = head (variantsOf palette);
            other = filter (e: e.variant == mode && lib.hasPrefix (head (lib.splitString "-" palette)) e.id) (
              builtins.attrValues schemes
            );
          in
          [
            ''rot.appearance.palette = "${palette}" has only a ${v} variant, but rot.appearance.mode = "${mode}". Set rot.appearance.mode = "${v}"${
              lib.optionalString (other != [ ])
                ", or choose a ${mode} palette such as ${quoted (lib.unique (map (e: e.id) (lib.take 4 other)))}"
            }.''
          ];
      fontProblem = lib.concatMap (
        cat:
        let
          id = fonts.${cat} or null;
          inCat = builtins.attrNames (lib.filterAttrs (_: e: e.category == cat) fontEntries);
          close = suggest inCat id;
        in
        if id == null || (fontEntries ? ${id} && fontEntries.${id}.category == cat) then
          [ ]
        else if fontEntries ? ${id} then
          [
            ''rot.appearance.fonts.${cat} = "${id}" is a ${fontEntries.${id}.category} font; ${cat} fonts: ${quoted inCat}.''
          ]
        else
          [
            "rot.appearance.fonts.${cat} = ${builtins.toJSON id} is not in Rot's font catalog${
              if close == [ ] then "" else " (close matches: ${quoted close})"
            }. `rot theme fonts` lists them; any other installed family can be set with fonts.fontconfig.defaultFonts."
          ]
      ) fontCategories;
      size = fonts.size or null;
      sizeProblem =
        lib.optional
          (size != null && !(builtins.isInt size && size >= fontSizes.min && size <= fontSizes.max))
          "rot.appearance.fonts.size = ${builtins.toJSON size} must be a whole number of points from ${toString fontSizes.min} to ${toString fontSizes.max}.";
    in
    paletteProblem ++ accentProblem ++ modeProblem ++ fontProblem ++ sizeProblem;

  resolve =
    appearance@{
      theme,
      palette,
      accent,
      mode,
      fonts ? { },
      pixelScale ? 1,
      ...
    }:
    let
      found = problems appearance;
      native = theme == "native";
      fontRoles = removeAttrs resolved [
        "ids"
        "packages"
      ];
      resolved = resolveFonts fonts;
      modes = if native then modeNames else variantsOf palette;
      entry =
        m:
        palettes.${palette}.variants.${m}
          or (throw "rot appearance: palette ${palette} has no ${m} variant (available: ${concatStringsSep ", " modes})");
    in
    if found != [ ] then
      throw (head found)
    else
      {
        inherit
          theme
          palette
          accent
          mode
          native
          modes
          entry
          pixelScale
          ;
        fonts = resolved;
        roles = m: roles (entry m) accent fontRoles;
        ansi = m: ansiOf (entry m).colors;
        console =
          m:
          let
            e = entry m;
          in
          if e.console != null then e.console else map colors.bare (ansiOf e.colors);
        gnomeAccent =
          m:
          let
            spec = parseAccent accent;
          in
          if spec.kind == "named" then spec.gnome else gnomeAccentOf (roles (entry m) accent { }).accent;
      };

  # /etc/rot/palettes.json -----------------------------------------------------

  json = builtins.toJSON {
    default = {
      palette = "rot-minimal";
      accent = "palette";
    };
    palettes = map (e: {
      inherit (e)
        id
        scheme
        name
        author
        source
        variant
        license
        colors
        ;
      accent = (derived e.colors // e.roles).accent;
    }) entries;
    accents = map (a: { inherit (a) id name color; }) (builtins.attrValues accents);
    schemes = schemeData.source;
    fonts = {
      defaults = fontData.defaults // {
        size = fontSizes.default;
      };
      sizes = {
        inherit (fontSizes) min max;
      };
      families = map (f: {
        inherit (f)
          id
          name
          family
          category
          package
          note
          ;
      }) (builtins.attrValues fonts);
    };
  };
in
{
  inherit
    palettes
    accents
    problems
    resolve
    json
    modeNames
    fontCategories
    fontSizes
    fonts
    resolveFonts
    colors
    ;
}
